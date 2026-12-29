//! The home page: the spaces of the project in front, the packages of the registry and the examples.

use std::path::Path;

use crate::app::relative_to_root;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, card, ghost_button, icon_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::work::{Kind, Listed, WorkOp, WorkReply, of_project};

use crate::ui::spaces::code::{Code, Did, ask, odd};
use crate::ui::spaces::tone;

/// The user wants the list of the spaces that run.
pub struct ToRunning;

impl EventEmitter<ToRunning> for Library {}

/// The projects that the window has open, with their folders.
type Projects = Vec<(ProjectId, String)>;

pub struct Library {
    code: Entity<Code>,
    /// What the host said, by the project that it was asked for. `None` is for no project.
    lists: Vec<(Option<ProjectId>, Vec<Listed>)>,
    listed: bool,
    /// The projects of the lists.
    projects: Projects,
}

/// The open project that has this space as its own.
fn holder(path: &str, projects: &Projects) -> Option<ProjectId> {
    let within = |(id, root): &(ProjectId, String)| {
        let rel = relative_to_root(Path::new(path), root)?;
        of_project(&rel).then_some((*id, rel.len()))
    };
    let all = projects.iter().filter_map(within);
    all.min_by_key(|(_, depth)| *depth).map(|(id, _)| id)
}

/// The groups of the page, in their order: the spaces of the project in front with those of the
/// application that the other open projects hold, the packages, and the built-in examples when
/// `examples` says so. `front` says which of the open projects are the one in front: itself and its
/// linked workspaces. A space of a project that is not open is not on the page.
fn groups<'a>(
    spaces: &[&'a Listed],
    projects: &Projects,
    front: impl Fn(ProjectId) -> bool,
    examples: bool,
) -> [(&'static str, Vec<&'a Listed>); 3] {
    let of = |kind: Kind| {
        let spaces = spaces.iter().copied();
        spaces.filter(|s| s.kind == kind).collect::<Vec<_>>()
    };
    let current = spaces.iter().copied();
    let current = current.filter(|s| {
        let holder = holder(&s.path, projects);
        is_dev(s.kind) && holder.is_some_and(|id| s.is_app() || front(id))
    });
    [
        ("Current project", current.collect()),
        ("Registry", of(Kind::Package)),
        (
            "Examples",
            if examples {
                of(Kind::Example)
            } else {
                Vec::new()
            },
        ),
    ]
}

impl Library {
    pub fn new(code: Entity<Code>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&code, |this, _, did, cx| {
            if matches!(did, Did::Listed) {
                this.list(cx);
            }
        })
        .detach();
        let hub = code.read(cx).hub.clone();
        let projects = hub.read(cx).projects.clone();
        cx.observe(&hub, |this, hub, cx| {
            if this.projects != hub.read(cx).projects {
                this.projects = hub.read(cx).projects.clone();
                this.list(cx);
            }
            // The switches of the settings are in the hub too.
            cx.notify();
        })
        .detach();
        let mut this = Library {
            code,
            lists: Vec::new(),
            listed: false,
            projects,
        };
        this.list(cx);
        this
    }

    /// Each space once, whichever project it was listed for.
    fn spaces(&self) -> Vec<&Listed> {
        let mut out: Vec<&Listed> = Vec::new();
        for space in self.lists.iter().flat_map(|(_, spaces)| spaces) {
            if out.iter().all(|s| s.path != space.path) {
                out.push(space);
            }
        }
        out
    }

    /// Are the files of the space at this path the user's to change?
    pub fn edits(&self, path: &str) -> bool {
        self.spaces().iter().any(|s| s.path == path && s.editable)
    }

    /// Is the space at this path on the list?
    pub fn has(&self, path: &str) -> bool {
        self.spaces().iter().any(|s| s.path == path)
    }

    /// Read the list again, unless the first answer is still on its way.
    pub fn list_again(&mut self, cx: &mut Context<Self>) {
        if self.listed {
            self.list(cx);
        }
    }

    pub fn list(&mut self, cx: &mut Context<Self>) {
        let hub = self.code.read(cx).hub.clone();
        let mut asked: Vec<_> = self.projects.iter().map(|(id, _)| Some(*id)).collect();
        if asked.is_empty() {
            asked.push(None);
        }
        self.lists.retain(|(project, _)| asked.contains(project));
        for project in asked {
            let then = move |this: &mut Self, result, _: &mut Window, cx: &mut Context<Self>| {
                let known = this.projects.iter().any(|(id, _)| Some(*id) == project);
                // The project left the window, and the answers for the others come.
                if !known && !(project.is_none() && this.projects.is_empty()) {
                    return;
                }
                this.listed = true;
                match result {
                    Ok(WorkReply::List { spaces }) => {
                        this.lists.retain(|(id, _)| *id != project);
                        this.lists.push((project, spaces));
                    }
                    Ok(_) => this.code.update(cx, |code, cx| code.fail(odd(), cx)),
                    Err(why) => this.code.update(cx, |code, cx| code.fail(why, cx)),
                }
                cx.notify();
            };
            ask(&hub, project, WorkOp::List, cx, then);
        }
    }

    fn choose(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for path in paths {
                    let path = path.to_string_lossy().into_owned();
                    this.code.update(cx, |code, cx| code.add(path, cx));
                }
            });
        })
        .detach();
    }
}

impl Render for Library {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = self.code.read(cx).hub.clone();
        let examples = hub.read(cx).examples();
        let runs = !hub.read(cx).open.is_empty();
        let front = |id| hub.read(cx).in_front(id, cx);
        let groups = groups(&self.spaces(), &self.projects, front, examples);
        let groups = groups.map(|(title, spaces)| {
            let cards = spaces.iter().map(|s| {
                // The rules of a project do not count for a space of the application.
                let front = hub.read(cx).project().filter(|_| !s.is_app());
                let off = !hub.read(cx).effective(front, &s.id).enabled;
                // A space of an open project runs under it, and any other one under the one in front.
                let project = holder(&s.path, &self.projects).or(hub.read(cx).project());
                let runs = hub.read(cx).find(&s.path, project, cx);
                let runs = runs.map(|(_, view)| view.read(cx).phase.word());
                space_card(&self.code, s, off, project, runs)
            });
            let cards: Vec<AnyElement> = cards.collect();
            (title, cards)
        });
        let new = self.code.clone();
        let shown = groups.into_iter().filter(|(_, cards)| !cards.is_empty());
        let shown: Vec<AnyElement> = shown.map(|(title, cards)| group(title, cards)).collect();
        crate::ui::kit::scroll_area(
            div()
                .id("spaces-home-page")
                .size_full()
                .overflow_y_scroll()
                .p_6()
                .flex()
                .flex_col()
                .gap_5()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_size(theme::font_display())
                                .text_color(theme::text())
                                .child("Spaces"),
                        )
                        .when(runs, |row| {
                            row.child(icon_button(
                                "spaces-running",
                                tone::icon("activity").unwrap_or_else(|| Icon::new(IconName::Cpu)),
                                "Running spaces",
                                false,
                                cx.listener(|_, _, _, cx| cx.emit(ToRunning)),
                            ))
                        })
                        .children((!crate::IN_PAGE).then(|| {
                            ghost_button(
                                "add-folder",
                                Some(IconName::FolderOpen),
                                "Open folder\u{2026}",
                                cx.listener(|this, _, window, cx| this.choose(true, window, cx)),
                            )
                        }))
                        .children((!crate::IN_PAGE).then(|| {
                            kit::text_button(
                                "open-package",
                                kit::ButtonStyle::Ghost,
                                tone::icon("package"),
                                "Open package\u{2026}",
                                cx.listener(|this, _, window, cx| this.choose(false, window, cx)),
                            )
                        }))
                        .child(kit::primary_button(
                            "new-space",
                            Some(IconName::Plus),
                            "New space\u{2026}",
                            move |_, window, cx| {
                                new.update(cx, |code, cx| code.ask_new(window, cx))
                            },
                        ))
                        .child(icon_button(
                            "list-again",
                            IconName::RotateCw,
                            "Read the list again",
                            false,
                            cx.listener(|this, _, _, cx| this.list(cx)),
                        )),
                )
                .when(!self.listed, |this| {
                    this.child(kit::loading("spaces-listing", Some("Looking for spaces")))
                })
                .children(shown),
        )
    }
}

fn group(title: &'static str, cards: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Title))
                .text_color(theme::text_muted())
                .child(title),
        )
        .child(div().flex().flex_wrap().gap_3().children(cards))
        .into_any_element()
}

/// Why a space does not open: the switches of the settings say so.
const OFF: &str = "Off in the settings";

/// Does the play button of a space work? One that does not read can still be mended in the editor,
/// and not from a package.
pub fn opens(s: &Listed, off: bool) -> bool {
    !off && unmet(s).is_none() && (s.error.is_none() || s.editable)
}

/// Why this build of Kubiq does not load the space (`requires` in its manifest).
fn unmet(s: &Listed) -> Option<&'static str> {
    s.manifest.as_ref().and_then(|m| m.unmet())
}

/// Does this space run from the folder in which it is written? A published one never changes.
pub fn is_dev(kind: Kind) -> bool {
    matches!(kind, Kind::Project | Kind::Mine | Kind::Added)
}

fn dev_badge() -> impl IntoElement {
    kit::badge("dev", theme::warning())
}

fn space_card(
    code: &Entity<Code>,
    s: &Listed,
    off: bool,
    project: Option<ProjectId>,
    runs: Option<(Rgba, &'static str)>,
) -> AnyElement {
    let id = |what: &str| SharedString::from(format!("space-{what}-{}", s.path));
    let icon = s.icon.as_deref().and_then(tone::icon);
    let icon = icon.unwrap_or_else(|| Icon::new(IconName::Frame));
    fn act(
        code: &Entity<Code>,
        s: &Listed,
        f: impl Fn(&mut Code, String, &str, &mut Window, &mut Context<Code>) + 'static,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let (code, path, name) = (code.clone(), s.path.clone(), s.name.clone());
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            code.update(cx, |code, cx| f(code, path.clone(), &name, window, cx));
        }
    }
    let named = |name: &str| tone::icon(name).unwrap_or_else(|| Icon::new(IconName::File));
    let path = s.path.clone();
    let (open, broken, kind) = (code.clone(), s.error.is_some(), s.kind);
    let name = s.name.clone();
    let tags = s.manifest.as_ref().map(|m| m.space.tags.join(" \u{b7} "));
    let tags = tags.filter(|tags| !tags.is_empty());
    let reads = !broken || s.editable;
    let opens = opens(s, off);
    let unmet = unmet(s);
    let faint = off || unmet.is_some();
    let ink = |colour| if faint { theme::text_faint() } else { colour };
    let words = s.error.clone().or(unmet.map(Into::into));
    let edge = match broken {
        true => theme::danger(),
        false => theme::border_focus(),
    };
    card(id("card"), edge, false)
        .w(px(300.))
        .h(px(136.))
        .px_3()
        .pt_3()
        .pb_1()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    icon.with_size(theme::icon_lg())
                        .text_color(ink(theme::accent())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme::font(Family::Chrome, Role::Title))
                        .text_color(ink(theme::text()))
                        .child(s.name.clone()),
                )
                .when(s.is_app(), |row| row.child(kit::type_tag("App")))
                .when(is_dev(kind), |row| row.child(dev_badge())),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(match broken {
                    true => theme::danger(),
                    false => ink(theme::text_muted()),
                })
                .line_clamp(if tags.is_some() { 1 } else { 2 })
                .text_ellipsis()
                .child(words.unwrap_or_else(|| s.description.clone())),
        )
        .children(tags.map(|tags| {
            div()
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(tags)
        }))
        .child(
            div()
                .flex()
                .items_center()
                // It runs in the project in front, and Open brings it forward.
                .children(runs.map(|(ink, word)| {
                    div()
                        .flex_none()
                        .pr_2()
                        .child(kit::state_chip(word, ink, 1.0))
                }))
                .child(
                    mono(
                        if off { OFF.into() } else { s.version.clone() },
                        theme::text_faint(),
                    )
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(theme::font(Family::Content, Role::Meta)),
                )
                .child(if opens {
                    icon_button(
                        id("open"),
                        IconName::Play,
                        "Open",
                        false,
                        act(code, s, move |code, path, name, window, cx| match broken {
                            true => code.edit(name.into(), path, cx),
                            false => code.open(path, project, window, cx),
                        }),
                    )
                    .into_any_element()
                } else {
                    kit::ghost_button_if(
                        id("open"),
                        Some(IconName::Play),
                        "",
                        false,
                        match unmet {
                            _ if off => OFF,
                            Some(why) => why,
                            None => "Package not readable",
                        },
                        |_, _, _| {},
                    )
                    .into_any_element()
                })
                .when(reads, |row| {
                    row.when(s.editable, |row| {
                        row.child(icon_button(
                            id("code"),
                            named("code"),
                            "Edit code",
                            false,
                            act(code, s, |code, path, name, _, cx| {
                                code.edit(name.into(), path, cx)
                            }),
                        ))
                    })
                    .child(icon_button(
                        id("clone"),
                        named("copy-plus"),
                        "Clone\u{2026}",
                        false,
                        act(code, s, |code, path, name, window, cx| {
                            let project = code.hub.read(cx).project();
                            code.ask_clone(path, project, name, window, cx)
                        }),
                    ))
                })
                .when(s.editable && !broken, |row| {
                    row.child(icon_button(
                        id("publish"),
                        named("package"),
                        "Publish\u{2026}",
                        false,
                        act(code, s, move |code, path, name, _, cx| {
                            code.publish(name, path, project, cx)
                        }),
                    ))
                })
                .when(s.forgettable, |row| {
                    row.child(icon_button(
                        id("forget"),
                        IconName::Close,
                        "Take it off the list. No file is deleted.",
                        false,
                        act(code, s, |code, path, _, _, cx| code.forget(path, cx)),
                    ))
                }),
        )
        .on_click(move |_, window, cx| {
            if opens {
                open.update(cx, |code, cx| match broken {
                    true => code.edit(name.clone(), path.clone(), cx),
                    false => code.open(path.clone(), project, window, cx),
                });
            }
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(kind: Kind) -> Listed {
        Listed {
            path: "/a".into(),
            id: "a".into(),
            manifest: None,
            asks: Vec::new(),
            scopes: Vec::new(),
            signer: None,
            name: "A".into(),
            description: String::new(),
            icon: None,
            version: "1".into(),
            error: None,
            kind,
            editable: true,
            forgettable: false,
        }
    }

    #[test]
    fn a_space_with_a_need_opens_only_where_the_build_meets_it() {
        let toml =
            "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1\"\napi = \"0.7\"\n";
        let read = |more: &str| Listed {
            manifest: kubiq_spaces::manifest::Manifest::parse(&format!("{toml}{more}"))
                .ok()
                .map(Box::new),
            ..listed(Kind::Mine)
        };
        assert!(opens(&read(""), false));
        let fast = opens(&read("requires = [\"gpui-fast\"]\n"), false);
        assert_eq!(fast, cfg!(feature = "gpui-fast"));
        let nsh = opens(&read("[ui]\nnsh = true\n"), false);
        assert_eq!(nsh, cfg!(feature = "nsh"));
    }

    #[test]
    fn the_page_has_the_spaces_of_the_project_in_front_and_no_other() {
        let at = |path: &str, kind| Listed {
            path: path.into(),
            ..listed(kind)
        };
        let of_app = |space: Listed| {
            let text = "manifest = 1\n[space]\nid = \"a.b\"\nname = \"A\"\nversion = \"1\"\nscope = \"app\"\n";
            let manifest = kubiq_spaces::manifest::Manifest::parse(text).ok();
            Listed {
                manifest: manifest.map(Box::new),
                ..space
            }
        };
        let project = |path: &str| (ProjectId::generate(), path.to_string());
        let (site, own) = (project("/work/site"), project("/work/pong"));
        let all = [
            at("/work/site/spaces/board", Kind::Project),
            at("/work/pong", Kind::Added),
            of_app(at("/work/pong/spaces/clock", Kind::Project)),
            of_app(at("/work/closed", Kind::Added)),
            at("/library/old", Kind::Mine),
            at("/registry/a", Kind::Package),
            at("/examples/b", Kind::Example),
        ];
        let all: Vec<&Listed> = all.iter().collect();
        let paths = |projects: &Projects, front: ProjectId, examples| {
            groups(&all, projects, |id| id == front, examples).map(|(_, spaces)| {
                let paths = spaces.iter().map(|s| s.path.as_str());
                paths.collect::<Vec<_>>().join(" ")
            })
        };
        assert_eq!(paths(&vec![], site.0, false), ["", "/registry/a", ""]);
        let both = vec![site.clone(), own.clone()];
        // The space of the application is of the other project.
        assert_eq!(
            paths(&both, site.0, true),
            [
                "/work/site/spaces/board /work/pong/spaces/clock",
                "/registry/a",
                "/examples/b"
            ]
        );
        assert_eq!(
            paths(&both, own.0, false)[0],
            "/work/pong /work/pong/spaces/clock"
        );
        assert_eq!(holder("/work/pong", &both), Some(own.0));
        assert_eq!(holder("/work/site/spaces/board", &both), Some(site.0));
    }
}
