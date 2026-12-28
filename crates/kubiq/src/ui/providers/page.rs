//! The settings of one project provider.
//!
//! The page is read from top to bottom without opening anything: each group says its value in its
//! closed title. What a group holds comes from the description of the container, so a provider that
//! has no teams or no custom fields draws no control for them.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::{IconName, Sizable as _, Size};
use kubiq_proto::ids::ConnectionId;
use kubiq_proto::providers::{
    AgentRight, Category, CycleFilter, FieldKind, Others, Role as ItemRole, Setup, StandardField,
    States, Traits, Whose,
};
use kubiq_proto::tasksrc::{FacetValue, ProviderInfo};

use super::{Choice, category_cue, click, faint};
use crate::app::AppState;
use crate::app::{AgentAct, WorkEnd};
use crate::state::providers::named;
use crate::state::providers_page::{
    Group, Need, ProviderPage, ProvidersMenu, Test, container_name, container_word, count_line,
    text_key,
};
use crate::state::settings::Status;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    MultiPicker, PickerStyle, RowAction, Width, check_box, choice_group, delete_control,
    detail_banners, detail_page, discard_confirm, form_group, ghost_button, ghost_button_if,
    loading, mono, primary_button_if, removable_tag, row_action, row_verb, setting_row,
    status_line, text_field, toggle_pill, type_tag,
};
use crate::ui::{handler, indexed};

const ID: &str = "provider";

/// What every part of the page reads.
struct Draw<'a> {
    app: &'a AppState,
    page: &'a ProviderPage,
    traits: &'a Traits,
    view: Entity<AppState>,
}

pub(super) fn provider_page(
    app: &AppState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (Some(page), Some(info)) = (app.providers.page.as_ref(), app.provider_info()) else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let draw = Draw {
        app,
        page,
        traits: &info.traits,
        view: view.clone(),
    };
    let confirm = app.workbench.settings.detail.confirm_back.then(|| {
        discard_confirm(
            ID,
            click(&view, |this, _, cx| this.close_provider_page(cx)),
            click(&view, |this, _, cx| this.detail_keep(cx)),
        )
    });
    let mut body = vec![draw.header(info)];
    body.extend(draw.checklist());
    body.extend(draw.test_panel());
    body.push(form_group("Project provider", draw.top(info, window, cx)));
    body.push(form_group(
        "Settings",
        Group::ALL
            .into_iter()
            .filter(|group| group.shown(&page.binding.setup))
            .map(|group| draw.group(group, window, cx))
            .collect(),
    ));
    let title = page.binding.title().to_string();
    detail_page(
        ID,
        &["Project providers", &title],
        click(&view, |this, _, cx| this.provider_back(cx)),
        detail_banners([confirm]),
        body,
        draw.footer(info),
    )
}

impl Draw<'_> {
    fn setup(&self) -> &Setup {
        &self.page.binding.setup
    }

    fn id(&self, part: impl std::fmt::Display) -> ElementId {
        ElementId::Name(format!("{ID}-{part}").into())
    }

    // ── The top of the page ─────────────────────────────────────────

    /// What it is, what it matches now, and the two buttons that only read.
    fn header(&self, info: &ProviderInfo) -> AnyElement {
        let located = self.page.located();
        let blocked = format!("Choose the {} first", container_word(self.traits));
        let running = self.page.test == Test::Running;
        let mut line = vec![info.label.to_string()];
        if located {
            line.push(container_name(&self.page.binding).to_string());
        }
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(super::mark_square(&self.page.binding))
            .child(faint(&line.join(" \u{b7} ")))
            .children(self.setup().draft.then(|| type_tag("Draft")))
            .children(
                count_line(self.page.count)
                    .filter(|_| self.setup().tracker)
                    .map(|text| mono(text, theme::text_muted())),
            )
            .child(div().flex_1())
            .child(ghost_button_if(
                self.id("test"),
                Some(IconName::Play),
                "Test",
                located && !running,
                if located {
                    "The test runs".to_string()
                } else {
                    blocked.clone()
                },
                click(&self.view, |this, _, cx| this.test_provider(cx)),
            ))
            .child(ghost_button_if(
                self.id("explore"),
                Some(IconName::Search),
                "Explore\u{2026}",
                located,
                blocked,
                click(&self.view, |this, _, cx| this.open_explore(cx)),
            ))
            .into_any_element()
    }

    /// What a draft has and what it still needs, so that Activate being off explains itself.
    fn checklist(&self) -> Option<AnyElement> {
        if !self.setup().draft {
            return None;
        }
        let needs = self.page.needs();
        if needs.iter().all(|(_, done)| *done) {
            return Some(status_line(Status::Ok, "Ready. Press Activate to use it."));
        }
        let rows = needs
            .into_iter()
            // The pattern has a good default, so it is a step only while it is wrong.
            .filter(|(need, done)| *need != Need::Pattern || !done)
            .map(|(need, done)| self.need(need, done));
        Some(form_group("To activate", rows.collect()))
    }

    fn need(&self, need: Need, done: bool) -> AnyElement {
        let mut text = capitalised(&need.verb(self.traits));
        let mut status = if done { Status::Ok } else { Status::Pending };
        if need == Need::Test {
            text = match &self.page.test {
                Test::Done(report) if report.passed() => "The test passed".into(),
                Test::Done(_) | Test::Refused(_) => {
                    status = Status::Error;
                    "The test failed. The reason is below. Correct it and test again".into()
                }
                Test::Running => "The test runs\u{2026}".into(),
                Test::None if self.page.located() => "Press Test".into(),
                Test::None => {
                    format!("Press Test, after the {}", container_word(self.traits))
                }
            };
        }
        status_line(status, &text)
    }

    fn test_panel(&self) -> Option<AnyElement> {
        let rows = match &self.page.test {
            Test::None => return None,
            Test::Running => vec![
                loading(
                    self.id("testing"),
                    Some(&format!("Testing {}\u{2026}", self.page.binding.title())),
                )
                .into_any_element(),
            ],
            Test::Refused(why) => vec![self.refused(&why.to_string())],
            Test::Done(report) => {
                let passed = report.passed();
                if passed && report.lines.iter().all(|line| line.ok) {
                    // One line: a test that passed does not push the form down.
                    let text = format!("Test passed. Signed in as {}.", report.who);
                    return Some(status_line(Status::Ok, &text));
                }
                let mut rows = vec![status_line(
                    if passed {
                        Status::Warning
                    } else {
                        Status::Error
                    },
                    if passed {
                        "Test passed, with limits."
                    } else {
                        "Test failed."
                    },
                )];
                if !passed && !report.who.is_empty() {
                    rows.push(status_line(
                        Status::Ok,
                        &format!("Signed in as {}", report.who),
                    ));
                }
                let lines = report.lines.iter().filter(|line| !passed || !line.ok);
                let provider = self
                    .app
                    .connection(self.page.binding.connection)
                    .map_or("", |held| held.provider.label());
                rows.extend(lines.enumerate().map(|(at, line)| {
                    let text = if line.note.is_empty() {
                        line.label.clone()
                    } else {
                        format!("{} \u{b7} {}", line.label, line.note)
                    };
                    crate::ui::connect::with_reach_link(
                        format!("provider-test-line-{at}"),
                        status_line(if line.ok { Status::Ok } else { Status::Error }, &text),
                        provider,
                        line,
                    )
                }));
                rows
            }
        };
        Some(form_group("Test", rows))
    }

    /// A refusal, and the way to the form of the connection.
    fn refused(&self, text: &str) -> AnyElement {
        let connection = self.page.binding.connection;
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(status_line(Status::Error, text)),
            )
            .children(self.app.connection(connection).map(|_| {
                row_verb(
                    self.id("reconnect"),
                    "Reconnect",
                    true,
                    "",
                    click(&self.view, move |this, window, cx| {
                        this.reconnect_provider(connection, window, cx)
                    }),
                )
            }))
            .into_any_element()
    }

    fn top(
        &self,
        info: &ProviderInfo,
        window: &Window,
        cx: &mut Context<AppState>,
    ) -> Vec<AnyElement> {
        let setup = self.setup();
        let words = &self.traits.words;
        let mut rows = vec![self.connection_row()];

        // ── Container ───────────────────────────────────────────────
        let known = self.page.containers.as_deref().unwrap_or_default();
        let selected = known
            .iter()
            .position(|one| one.id == self.page.binding.container);
        let unset = if self.page.containers.is_none() {
            "Reading\u{2026}".to_string()
        } else if self.page.located() {
            container_name(&self.page.binding).to_string()
        } else {
            "Choose\u{2026}".to_string()
        };
        rows.push(setting_row(
            &words.container,
            &format!("The {} at {}.", container_word(self.traits), info.label),
            Choice {
                id: format!("{ID}-container"),
                menu: ProvidersMenu::Container,
                unset: &unset,
                items: known.iter().map(|one| one.name.clone()).collect(),
                selected,
                search: true,
            }
            .draw(self.app, &self.view, |this, at, _, cx| {
                this.pick_provider_container(at, cx)
            }),
        ));
        rows.extend(crate::ui::connect::short_list_line(
            self.app,
            "provider-container-limit",
            Some(self.page.binding.connection),
        ));
        if let Some(why) = &self.page.refused {
            rows.push(self.refused(&why.to_string()));
        }

        // ── Teams ───────────────────────────────────────────────────
        let teams = self
            .page
            .description
            .as_ref()
            .map_or(&[][..], |described| &described.teams);
        if self.traits.teams && setup.tracker && !(teams.is_empty() && setup.teams.is_empty()) {
            rows.push(setting_row(
                "Teams",
                "None picked is every team.",
                self.facets(
                    ("team", "Every team"),
                    ProvidersMenu::Teams,
                    teams,
                    &setup.teams,
                    |this, team, cx| this.toggle_provider_team(team, cx),
                ),
            ));
        }

        // ── Use it for ──────────────────────────────────────────────
        if self.traits.tracker && self.traits.forge {
            let repos = match setup.repos.len() {
                0 => String::new(),
                1 => " \u{b7} 1 repository".to_string(),
                n => format!(" \u{b7} {n} repositories"),
            };
            let tick = |tracker: bool, label: String, on: bool| {
                crate::ui::kit::check_label(
                    self.id(format!("use-{tracker}")),
                    label,
                    on,
                    true,
                    click(&self.view, move |this, _, cx| {
                        this.toggle_provider_use(tracker, cx)
                    }),
                )
            };
            rows.push(setting_row(
                "Use it for",
                "At least one.",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(tick(true, words.items.clone(), setup.tracker))
                    .child(tick(false, format!("Pull requests{repos}"), setup.forge))
                    .into_any_element(),
            ));
        }

        if setup.tracker {
            rows.push(setting_row(
                &format!("Changes to {}", words.items.to_lowercase()),
                if setup.view_only {
                    "Kubiq only shows them. It changes no state and writes nothing to them."
                } else {
                    "Kubiq can change them. View only shows them and writes nothing."
                },
                self.choice(
                    "changes",
                    &["Allowed", "View only"],
                    usize::from(setup.view_only),
                    |this, at, cx| this.set_provider_view_only(at == 1, cx),
                ),
            ));
        }

        rows.push(setting_row(
            "Short name",
            "Its mark on every row.",
            self.text(text_key::NAME, window, cx),
        ));
        let swatches = (0..theme::project_colour_count()).map(|at| {
            div()
                .id(self.id(format!("colour-{at}")))
                .size(px(18.))
                .rounded(px(4.))
                .bg(theme::project_colour(at))
                .cursor_pointer()
                .border_2()
                .border_color(if setup.colour % theme::project_colour_count() == at {
                    theme::text_strong()
                } else {
                    theme::border()
                })
                .on_click(click(&self.view, move |this, _, cx| {
                    this.set_provider_colour(at, cx)
                }))
        });
        rows.push(setting_row(
            "Colour",
            "",
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .children(swatches)
                .into_any_element(),
        ));
        rows
    }

    fn connection_row(&self) -> AnyElement {
        let offered = self
            .app
            .providers
            .connections(&self.app.workbench.settings.host.connections);
        let ids: Vec<ConnectionId> = offered.iter().map(|one| one.id).collect();
        let mut items: Vec<String> = offered
            .iter()
            .map(|one| named(one.provider.label(), &one.label))
            .collect();
        items.push("New connection\u{2026}".into());
        let selected = ids
            .iter()
            .position(|id| *id == self.page.binding.connection);
        setting_row(
            "Connection",
            "The account that Kubiq reads and writes with.",
            Choice {
                id: format!("{ID}-connection"),
                menu: ProvidersMenu::Connection,
                unset: "Connection not found",
                items,
                selected,
                search: false,
            }
            .draw(
                self.app,
                &self.view,
                move |this, at, window, cx| match ids.get(at) {
                    Some(id) => this.pick_provider_connection(*id, cx),
                    None => this.new_provider_connection(window, cx),
                },
            ),
        )
    }

    // ── The groups ──────────────────────────────────────────────────

    /// One group: its title and its value, and its rows when it is open.
    fn group(&self, group: Group, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
        let located = self.page.located();
        let open = located && self.page.open.contains(&group);
        let head = div()
            .id(self.id(format!("group-{group:?}")))
            .h(px(34.))
            .flex()
            .items_center()
            .gap_3()
            .when(located, |this| {
                this.cursor_pointer()
                    .hover(|this| this.bg(theme::hover()))
                    .on_click(click(&self.view, move |this, _, cx| {
                        this.toggle_provider_group(group, cx)
                    }))
            })
            .child(
                gpui_component::Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(110.))
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(if located {
                        theme::text_strong()
                    } else {
                        theme::text_faint()
                    })
                    .child(SharedString::from(group.label())),
            )
            .child(
                faint(&self.page.summary(group, self.traits))
                    .flex_1()
                    .min_w(px(0.))
                    .truncate(),
            );
        div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(theme::border())
            .child(head)
            .when(open, |this| {
                let rows = if self.page.description.is_none() {
                    vec![
                        loading(
                            self.id(format!("reading-{group:?}")),
                            Some("Reading\u{2026}"),
                        )
                        .into_any_element(),
                    ]
                } else {
                    self.rows(group, window, cx)
                };
                this.child(div().pl_6().pb_3().flex().flex_col().children(rows))
            })
            .into_any_element()
    }

    fn rows(&self, group: Group, window: &Window, cx: &mut Context<AppState>) -> Vec<AnyElement> {
        match group {
            Group::Scope => self.scope(),
            Group::Assignee => self.assignee(),
            Group::Types => self.types(),
            Group::States => self.states(window, cx),
            Group::Filters => self.filters(window, cx),
            Group::Fields => self.fields(),
            Group::NewItem => self.new_item(window, cx),
            Group::Work => self.work(window, cx),
            Group::Agents => self.agents(),
        }
    }

    fn scope(&self) -> Vec<AnyElement> {
        let setup = self.setup();
        let mut rows = Vec::new();
        if setup.forge && self.traits.repos {
            let repos = self
                .page
                .description
                .as_ref()
                .map_or(&[][..], |described| &described.repos);
            rows.push(setting_row(
                "Repositories",
                "Where pull requests are read. None picked is every repository.",
                self.facets(
                    ("repo", "Every repository"),
                    ProvidersMenu::Repos,
                    repos,
                    &setup.repos,
                    |this, repo, cx| this.toggle_provider_repo(repo, cx),
                ),
            ));
        }
        if rows.is_empty() {
            rows.push(
                faint(&format!(
                    "The {} above is the whole scope.",
                    container_word(self.traits)
                ))
                .into_any_element(),
            );
        }
        rows
    }

    fn assignee(&self) -> Vec<AnyElement> {
        let setup = self.setup();
        let people = self
            .page
            .description
            .as_ref()
            .map_or(&[][..], |described| &described.people);
        let mut offered = vec![Whose::Me, Whose::Unassigned];
        if self.traits.teams {
            offered.push(Whose::Team);
        }
        offered.push(Whose::Everyone);
        // A chosen person is a pill of its own. The picker adds one.
        offered.extend(
            setup
                .whose
                .iter()
                .filter(|one| matches!(one, Whose::Person { .. }))
                .cloned(),
        );
        let pills = offered.into_iter().enumerate().map(|(at, one)| {
            let on = setup.whose.contains(&one);
            toggle_pill(
                self.id(format!("whose-{at}")),
                one.label().to_string(),
                theme::accent(),
                on,
                click(&self.view, move |this, _, cx| {
                    this.toggle_provider_whose(one.clone(), cx)
                }),
            )
        });
        let others: Vec<Whose> = people
            .iter()
            .filter(|person| !person.me)
            .map(|person| Whose::Person {
                id: person.id.clone(),
                name: person.name.clone(),
            })
            .filter(|one| !setup.whose.contains(one))
            .collect();
        let mut rows = vec![setting_row(
            "Starts on",
            "The work item list starts on these people.",
            self.wrap(pills),
        )];
        if !others.is_empty() {
            rows.push(setting_row(
                "Add a person",
                "",
                Choice {
                    id: format!("{ID}-person"),
                    menu: ProvidersMenu::Person,
                    unset: "Choose\u{2026}",
                    items: others.iter().map(|one| one.label().to_string()).collect(),
                    selected: None,
                    search: true,
                }
                .draw(self.app, &self.view, move |this, at, _, cx| {
                    if let Some(one) = others.get(at) {
                        this.toggle_provider_whose(one.clone(), cx);
                    }
                }),
            ));
        }
        if setup.view_only {
            return rows;
        }
        rows.push(setting_row(
            "Changing someone else's item",
            "",
            self.choice(
                "others",
                &["Ask", "Never"],
                usize::from(setup.others == Others::Never),
                |this, at, cx| {
                    let others = if at == 1 { Others::Never } else { Others::Ask };
                    this.set_provider_others(others, cx);
                },
            ),
        ));
        rows
    }

    fn types(&self) -> Vec<AnyElement> {
        let roles = ItemRole::ALL;
        self.page
            .types()
            .iter()
            .map(|one| {
                let role = self.setup().role(&one.name, one.role);
                let (name, suggested) = (one.name.clone(), one.role);
                setting_row(
                    &one.name,
                    if one.custom {
                        "Custom: your team added it."
                    } else {
                        ""
                    },
                    Choice {
                        id: format!("{ID}-type-{name}"),
                        menu: ProvidersMenu::Type(name.clone()),
                        unset: "",
                        items: roles.iter().map(|role| role.label().to_string()).collect(),
                        selected: roles.iter().position(|held| *held == role),
                        search: false,
                    }
                    .draw(self.app, &self.view, move |this, at, _, cx| {
                        this.set_provider_type(name.clone(), roles[at], suggested, cx)
                    }),
                )
            })
            .collect()
    }

    fn states(&self, window: &Window, cx: &mut Context<AppState>) -> Vec<AnyElement> {
        let setup = self.setup();
        let mut rows: Vec<AnyElement> = self
            .page
            .states()
            .iter()
            .map(|state| {
                let category = setup.category(&state.id, state.category);
                let hidden = setup.states.get(&state.id).is_some_and(|held| held.hidden);
                let (id, suggested) = (state.id.clone(), state.category);
                let hide = {
                    let id = id.clone();
                    toggle_pill(
                        self.id(format!("hide-{id}")),
                        "Hidden",
                        theme::warning(),
                        hidden,
                        click(&self.view, move |this, _, cx| {
                            this.set_provider_state(
                                id.clone(),
                                suggested,
                                |held| held.hidden = !hidden,
                                cx,
                            )
                        }),
                    )
                };
                let pick = self.category(
                    format!("state-{id}"),
                    ProvidersMenu::State(id.clone()),
                    &Category::ALL,
                    category,
                    move |this, category, cx| {
                        this.set_provider_state(
                            id.clone(),
                            suggested,
                            |held| held.category = category,
                            cx,
                        )
                    },
                );
                self.pair(category_cue(category, &state.name), hide, pick)
            })
            .collect();

        // ── Labels that stand for states ────────────────────────────
        if self.traits.states == States::OpenClosed {
            rows.push(
                faint("Labels used as states: an open item with this label has this category.")
                    .pt_3()
                    .into_any_element(),
            );
            for (at, held) in setup.state_labels.iter().enumerate() {
                let remove = row_action(
                    self.id(format!("label-remove-{at}")),
                    RowAction::Delete,
                    click(&self.view, move |this, _, cx| {
                        this.edit_provider(
                            |page| {
                                page.binding.setup.state_labels.remove(at);
                            },
                            cx,
                        )
                    }),
                )
                .tip("Remove");
                let pick = self.category(
                    format!("label-{at}"),
                    ProvidersMenu::Label(at),
                    &[Category::Active, Category::Review],
                    held.category,
                    move |this, category, cx| {
                        this.edit_provider(
                            |page| page.binding.setup.state_labels[at].category = category,
                            cx,
                        )
                    },
                );
                rows.push(self.pair(category_cue(held.category, &held.label), remove, pick));
            }
            rows.push(setting_row(
                "Add a label",
                "Exactly as it is at the provider.",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.text(text_key::LABEL, window, cx))
                    .child(ghost_button(
                        self.id("label-add"),
                        Some(IconName::Plus),
                        "Add",
                        click(&self.view, |this, _, cx| this.add_provider_label(cx)),
                    ))
                    .into_any_element(),
            ));
        }

        // ── The states that Kubiq sets ──────────────────────────────
        if setup.view_only {
            rows.push(
                faint("This project provider is view only, so Kubiq sets no state.")
                    .pt_3()
                    .into_any_element(),
            );
            return rows;
        }
        rows.push(
            faint("What Kubiq sets, after you confirm:")
                .pt_3()
                .into_any_element(),
        );
        rows.push(self.end_row(
            "At the start",
            "Work on this offers it.",
            WorkEnd::Start,
            ProvidersMenu::Start,
            setup.start_state.as_deref(),
            Some((Category::Active, setup.work_state)),
        ));
        if setup.forge {
            rows.push(self.end_row(
                "On a pull request",
                "Open pull request offers it.",
                WorkEnd::Pull,
                ProvidersMenu::Pull,
                setup.pull_state.as_deref(),
                None,
            ));
        }
        rows.push(self.end_row(
            "At the end",
            "Finish offers it.",
            WorkEnd::End,
            ProvidersMenu::End,
            setup.end_state.as_deref(),
            Some((Category::Done, setup.finish_state)),
        ));
        rows
    }

    /// The state that Kubiq offers at one point of the work, or *Do not change it*. `first` is the
    /// category whose first state stands for *not chosen*, and whether a state is set at all.
    fn end_row(
        &self,
        label: &str,
        note: &str,
        end: WorkEnd,
        menu: ProvidersMenu,
        chosen: Option<&str>,
        first: Option<(Category, bool)>,
    ) -> AnyElement {
        let states = self.page.states();
        // What each row sets: whether it changes the state, and to which one.
        let mut offered: Vec<(bool, Option<String>)> = vec![(false, None)];
        let mut items = vec!["Do not change it".to_string()];
        if let Some(name) = first.and_then(|(category, _)| self.page.state_name(None, category)) {
            offered.push((true, None));
            items.push(format!("{name} (the first one)"));
        }
        for state in states {
            offered.push((true, Some(state.id.clone())));
            items.push(state.name.clone());
        }
        let on = first.map_or(chosen.is_some(), |(_, on)| on);
        let selected = offered
            .iter()
            .position(|(sets, id)| *sets == on && (!on || id.as_deref() == chosen))
            .unwrap_or(0);
        setting_row(
            label,
            note,
            Choice {
                id: format!("{ID}-end-{end:?}"),
                menu,
                unset: "",
                items,
                selected: Some(selected),
                search: false,
            }
            .draw(self.app, &self.view, move |this, at, _, cx| {
                if let Some((on, state)) = offered.get(at).cloned() {
                    this.set_provider_end(end, on, state, cx)
                }
            }),
        )
    }

    fn filters(&self, window: &Window, cx: &mut Context<AppState>) -> Vec<AnyElement> {
        let setup = self.setup();
        let words = &self.traits.words;
        let cycle = words.cycle.to_lowercase();
        let mut rows = vec![setting_row(
            &words.cycle,
            "",
            self.choice(
                "cycle",
                &[&format!("Current {cycle}"), "Any"],
                usize::from(setup.cycle == CycleFilter::Any),
                |this, at, cx| {
                    let cycle = if at == 1 {
                        CycleFilter::Any
                    } else {
                        CycleFilter::Current
                    };
                    this.set_provider_cycle(cycle, cx);
                },
            ),
        )];
        let facets = |areas: &[String]| -> Vec<FacetValue> {
            let one = |area: &String| FacetValue::new(area.clone(), area.clone());
            areas.iter().map(one).collect()
        };
        let areas = self
            .page
            .description
            .as_ref()
            .map(|described| facets(&described.areas))
            .unwrap_or_default();
        if !(areas.is_empty() && setup.areas.is_empty()) {
            rows.push(setting_row(
                "Areas",
                "Each one with the areas below it. None picked is every area.",
                self.facets(
                    ("area", "Every area"),
                    ProvidersMenu::Areas,
                    &areas,
                    &facets(&setup.areas),
                    |this, area, cx| this.toggle_provider_area(area.id, cx),
                ),
            ));
        }
        if let Some(language) = &words.query {
            rows.push(setting_row(
                language,
                "One more condition, in the provider's own language. Test runs it.",
                self.text(text_key::QUERY, window, cx),
            ));
        }
        rows
    }

    fn fields(&self) -> Vec<AnyElement> {
        let Some(described) = &self.page.description else {
            return Vec::new();
        };
        if described.fields.is_empty() {
            return vec![faint("This provider has no custom fields here.").into_any_element()];
        }
        let mut rows = vec![
            faint(
                "Where each custom field shows. A field can also fill one of Kubiq's standard \
                 fields.",
            )
            .into_any_element(),
        ];
        rows.extend(described.fields.iter().map(|field| {
            let held = self
                .setup()
                .fields
                .get(&field.key)
                .copied()
                .unwrap_or_default();
            let place = |at: usize, label: &str, on: bool| {
                let key = field.key.clone();
                toggle_pill(
                    self.id(format!("field-{}-{at}", field.key)),
                    label.to_string(),
                    theme::accent(),
                    on,
                    click(&self.view, move |this, _, cx| {
                        this.edit_provider(
                            |page| {
                                page.set_field(&key, |held| match at {
                                    0 => held.card = !on,
                                    1 => held.filter = !on,
                                    _ => held.detail = !on,
                                })
                            },
                            cx,
                        )
                    }),
                )
            };
            let places = [
                place(0, "Card", held.card),
                place(1, "Filter", held.filter),
                place(2, "Detail", held.detail),
            ];
            let unknown = field.kind == FieldKind::Unknown;
            let standard = StandardField::ALL;
            let key = field.key.clone();
            let fills = (!unknown).then(|| {
                Choice {
                    id: format!("{ID}-fills-{key}"),
                    menu: ProvidersMenu::Fills(key.clone()),
                    unset: "",
                    items: std::iter::once("Fills nothing".to_string())
                        .chain(standard.iter().map(|one| format!("Fills {}", one.label())))
                        .collect(),
                    selected: Some(
                        held.fills
                            .and_then(|one| standard.iter().position(|held| *held == one))
                            .map_or(0, |at| at + 1),
                    ),
                    search: false,
                }
                .draw(self.app, &self.view, move |this, at, _, cx| {
                    let fills = at.checked_sub(1).map(|at| standard[at]);
                    this.edit_provider(|page| page.set_fills(&key, fills), cx)
                })
            });
            setting_row(
                &field.label,
                if unknown {
                    "Unknown kind: shown as text"
                } else {
                    field.kind.label()
                },
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(places)
                    .children(fills)
                    .into_any_element(),
            )
        }));
        rows
    }

    fn new_item(&self, window: &Window, cx: &mut Context<AppState>) -> Vec<AnyElement> {
        let setup = self.setup();
        let tasks: Vec<String> = self
            .page
            .types()
            .iter()
            .filter(|one| {
                matches!(
                    setup.role(&one.name, one.role),
                    ItemRole::Task | ItemRole::Step
                )
            })
            .map(|one| one.name.clone())
            .collect();
        let current = self.page.new_type();
        let mut rows = vec![setting_row(
            "Type",
            "What a new item starts as.",
            Choice {
                id: format!("{ID}-new-type"),
                menu: ProvidersMenu::NewType,
                unset: "Choose\u{2026}",
                selected: current.and_then(|one| tasks.iter().position(|held| *held == one.name)),
                items: tasks.clone(),
                search: false,
            }
            .draw(self.app, &self.view, move |this, at, _, cx| {
                let name = tasks.get(at).cloned();
                this.edit_provider(|page| page.binding.setup.new_type = name, cx)
            }),
        )];
        let (Some(one), Some(described)) = (current, &self.page.description) else {
            return rows;
        };
        for key in &one.required {
            let field = described.fields.iter().find(|field| field.key == *key);
            let label = field.map_or(key.as_str(), |field| field.label.as_str());
            let control = if self.page.inputs.contains_key(&text_key::value(key)) {
                self.text(&text_key::value(key), window, cx)
            } else {
                let values: Vec<String> = match field {
                    Some(field) if !field.values.is_empty() => field.values.clone(),
                    _ => vec!["true".into(), "false".into()],
                };
                let key = key.clone();
                Choice {
                    id: format!("{ID}-value-{key}"),
                    menu: ProvidersMenu::Value(key.clone()),
                    unset: "Choose\u{2026}",
                    selected: setup
                        .new_values
                        .get(&key)
                        .and_then(|value| values.iter().position(|held| held == value)),
                    items: values.clone(),
                    search: values.len() > 8,
                }
                .draw(self.app, &self.view, move |this, at, _, cx| {
                    if let Some(value) = values.get(at) {
                        this.set_provider_value(key.clone(), value.clone(), cx);
                    }
                })
            };
            rows.push(setting_row(label, "Required by this type.", control));
        }
        rows
    }

    fn work(&self, window: &Window, cx: &mut Context<AppState>) -> Vec<AnyElement> {
        let setup = self.setup();
        let mut rows = Vec::new();
        if setup.tracker && !setup.view_only {
            rows.push(setting_row(
                "Assign it to me",
                "Ticked when the dialog opens. You can untick it there.",
                check_box(
                    self.id("work-assign"),
                    setup.work_assign,
                    click(&self.view, |this, _, cx| {
                        this.edit_provider(|page| page.binding.setup.work_assign ^= true, cx)
                    }),
                )
                .into_any_element(),
            ));
            rows.push(setting_row(
                "Change its state",
                "To the state under States.",
                check_box(
                    self.id("work-state"),
                    setup.work_state,
                    click(&self.view, |this, _, cx| {
                        this.edit_provider(|page| page.binding.setup.work_state ^= true, cx)
                    }),
                )
                .into_any_element(),
            ));
        }
        rows.push(setting_row(
            "Branch name",
            "{key} is the item's key and {slug} is its title.",
            self.text(text_key::PATTERN, window, cx),
        ));
        rows.push(match Setup::pattern_error(&setup.branch_pattern) {
            Some(error) => status_line(Status::Error, error),
            None => faint(&format!(
                "For example {}",
                setup.branch("1234", "Fix the login page")
            ))
            .into_any_element(),
        });
        rows
    }

    fn agents(&self) -> Vec<AnyElement> {
        let agents = &self.setup().agents;
        let row = |label: &str, note: &str, act: AgentAct, held: AgentRight| {
            // Reading is not a write, so it has no question to ask.
            let offered: &'static [AgentRight] = if act == AgentAct::Read {
                &[AgentRight::Allowed, AgentRight::Never]
            } else {
                &[AgentRight::Allowed, AgentRight::Ask, AgentRight::Never]
            };
            let labels: Vec<&str> = offered.iter().map(|right| right.label()).collect();
            setting_row(
                label,
                note,
                self.choice(
                    &format!("agent-{act:?}"),
                    &labels,
                    offered.iter().position(|right| *right == held).unwrap_or(0),
                    move |this, at, cx| this.set_provider_agent(act, offered[at], cx),
                ),
            )
        };
        let mut rows = vec![row(
            "Read",
            "Items, pull requests and comments.",
            AgentAct::Read,
            agents.read,
        )];
        if self.setup().tracker && !self.setup().view_only {
            rows.push(row("Comment", "", AgentAct::Comment, agents.comment));
            rows.push(row("Change the state", "", AgentAct::State, agents.state));
        }
        if self.setup().forge {
            rows.push(row("Open a pull request", "", AgentAct::Pull, agents.pull));
        }
        rows
    }

    // ── The footer ──────────────────────────────────────────────────

    fn footer(&self, info: &ProviderInfo) -> AnyElement {
        let draft = self.setup().draft;
        let view = &self.view;
        let (main, blocked) = if draft {
            let missing = self.page.missing(self.traits);
            (
                "Activate",
                (!missing.is_empty()).then(|| format!("To activate: {}.", missing.join(", "))),
            )
        } else {
            ("Save", self.page.cannot_save(self.traits))
        };
        let reason = blocked.clone().unwrap_or_default();
        let confirming = self.app.workbench.settings.detail.confirm_delete;
        let what = if draft { "draft" } else { "project provider" };
        let question = if draft {
            "The draft and its settings are deleted.".to_string()
        } else {
            format!(
                "Its items leave the Tasks mode. Nothing changes in {}, and missions that stand \
                 for its items stay on the Kubiq board.",
                info.label
            )
        };
        let delete = delete_control(
            ID,
            what,
            confirming,
            click(view, |this, _, cx| this.detail_ask_delete(cx)),
            click(view, |this, _, cx| this.remove_provider(cx)),
            click(view, |this, _, cx| this.detail_keep(cx)),
        );
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .children(confirming.then(|| faint(&question)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(delete)
                    .child(
                        faint(&reason)
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_right(),
                    )
                    .child(ghost_button(
                        self.id("cancel"),
                        None,
                        "Cancel",
                        click(view, |this, _, cx| this.provider_back(cx)),
                    ))
                    .children(draft.then(|| {
                        ghost_button(
                            self.id("save-draft"),
                            None,
                            "Save draft",
                            click(view, |this, _, cx| this.save_provider(false, cx)),
                        )
                    }))
                    .child(primary_button_if(
                        self.id("save"),
                        None,
                        main,
                        blocked.is_none(),
                        reason,
                        click(view, move |this, _, cx| this.save_provider(draft, cx)),
                    )),
            )
            .into_any_element()
    }

    // ── Controls ────────────────────────────────────────────────────

    fn wrap(&self, pills: impl IntoIterator<Item = impl IntoElement>) -> AnyElement {
        div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_1p5()
            .children(pills)
            .into_any_element()
    }

    /// One line of the state table: the cue, a control, and the category picker.
    fn pair(
        &self,
        cue: impl IntoElement,
        first: impl IntoElement,
        second: AnyElement,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_3()
            .py_1()
            .child(div().flex_1().min_w(px(0.)).child(cue))
            .child(first)
            .child(second)
            .into_any_element()
    }

    fn category(
        &self,
        id: String,
        menu: ProvidersMenu,
        offered: &[Category],
        held: Category,
        on_pick: impl Fn(&mut AppState, Category, &mut Context<AppState>) + 'static,
    ) -> AnyElement {
        let offered = offered.to_vec();
        Choice {
            id: format!("{ID}-{id}"),
            menu,
            unset: "",
            items: offered.iter().map(|one| one.label().to_string()).collect(),
            selected: offered.iter().position(|one| *one == held),
            search: false,
        }
        .draw(self.app, &self.view, move |this, at, _, cx| {
            on_pick(this, offered[at], cx)
        })
    }

    fn choice(
        &self,
        id: &str,
        labels: &[&str],
        selected: usize,
        on_pick: impl Fn(&mut AppState, usize, &mut Context<AppState>) + 'static,
    ) -> AnyElement {
        let view = self.view.clone();
        let options: Vec<(&str, Option<&str>)> =
            labels.iter().map(|label| (*label, None)).collect();
        choice_group(self.id(id), &options, selected, true, move |at, _, cx| {
            view.update(cx, |this, cx| on_pick(this, at, cx))
        })
        .into_any_element()
    }

    /// Some of the values that the container has: a list to search and tick, and a tag for each
    /// ticked value. The `×` of a tag unticks it, also when the container has the value no more.
    /// `every` is what no tick means.
    fn facets(
        &self,
        (id, every): (&str, &str),
        menu: ProvidersMenu,
        offered: &[FacetValue],
        chosen: &[FacetValue],
        on_toggle: impl Fn(&mut AppState, FacetValue, &mut Context<AppState>) + Clone + 'static,
    ) -> AnyElement {
        let ticked = offered
            .iter()
            .enumerate()
            .filter(|(_, value)| chosen.iter().any(|held| held.id == value.id))
            .map(|(at, _)| at);
        let summary = match chosen.len() {
            0 => every.to_string(),
            n => format!("{n} picked"),
        };
        let open = self.app.providers_menu_open(&menu);
        let picker = MultiPicker::new(self.id(format!("{id}-list")), every.to_string())
            .items(offered.iter().map(|value| value.label.as_str()))
            .selected(ticked)
            .summary(summary)
            .style(PickerStyle::Field)
            .searchable()
            .above_modal()
            .open(open)
            .on_toggle(handler(&self.view, move |this, _, cx| {
                this.open_providers_menu(menu.clone(), cx)
            }))
            .on_dismiss(handler(&self.view, |this, _, cx| {
                this.close_providers_menu(cx)
            }))
            .on_pick(indexed(&self.view, {
                let (offered, on_toggle) = (offered.to_vec(), on_toggle.clone());
                move |this, at, _, cx| {
                    if let Some(value) = offered.get(at) {
                        on_toggle(this, value.clone(), cx);
                    }
                }
            }));
        let tags = chosen.iter().map(|value| {
            let (held, on_toggle) = (value.clone(), on_toggle.clone());
            removable_tag(
                self.id(format!("{id}-{}", value.id)),
                self.id(format!("{id}-{}-remove", value.id)),
                value.label.clone(),
                value.label.clone(),
                theme::surface(),
                theme::accent(),
                theme::text(),
                false,
                |_, _, _| {},
                click(&self.view, move |this, _, cx| {
                    on_toggle(this, held.clone(), cx)
                }),
            )
        });
        div()
            .w(px(theme::SETTINGS_CONTROL_WIDTH))
            .flex()
            .flex_none()
            .flex_col()
            .gap_1p5()
            .child(picker)
            .when(!chosen.is_empty(), |this| {
                this.child(div().flex().flex_wrap().gap_1p5().children(tags))
            })
            .into_any_element()
    }

    /// A text field over the buffer of its key. The buffer arrives with the next frame.
    fn text(&self, key: &str, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
        match self.page.inputs.get(key) {
            Some(input) => text_field(
                self.id(format!("text-{key}")),
                input,
                Width::Fixed(px(theme::SETTINGS_CONTROL_WIDTH)),
                window,
                cx,
            )
            .into_any_element(),
            None => mono("\u{2026}", theme::text_faint()).into_any_element(),
        }
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
