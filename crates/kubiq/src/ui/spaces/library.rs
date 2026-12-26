//! The home page: every space that can be opened, by where it is.

use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, card, ghost_button, icon_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::work::{Kind, Listed, WorkOp, WorkReply};

use crate::ui::spaces::code::{Code, Did, ask, odd, own_project};
use crate::ui::spaces::tone;

pub struct Library {
    code: Entity<Code>,
    spaces: Vec<Listed>,
    listed: bool,
    /// The project whose own spaces are on the list.
    project: Option<ProjectId>,
}

/// The groups of the page, in their order. An added folder is one of the user's. The built-in
/// examples are there only when `examples` says so.
fn groups(spaces: &[Listed], examples: bool) -> [(&'static str, Vec<&Listed>); 4] {
    let of = |kinds: &[Kind]| {
        let spaces = spaces.iter();
        spaces.filter(|s| kinds.contains(&s.kind)).collect()
    };
    [
        ("This project", of(&[Kind::Project])),
        ("Yours", of(&[Kind::Mine, Kind::Added])),
        ("Registry", of(&[Kind::Package])),
        (
            "Examples",
            of(if examples { &[Kind::Example] } else { &[] }),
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
        let project = hub.read(cx).project();
        cx.observe(&hub, |this, hub, cx| {
            let project = hub.read(cx).project();
            if std::mem::replace(&mut this.project, project) != project {
                this.list(cx);
            }
            // The switches of the settings are in the hub too.
            cx.notify();
        })
        .detach();
        let mut this = Library {
            code,
            spaces: Vec::new(),
            listed: false,
            project,
        };
        this.list(cx);
        this
    }

    /// Where the space of this path is from, as far as the list says.
    pub fn kind(&self, path: &str) -> Option<Kind> {
        let space = self.spaces.iter().find(|s| s.path == path)?;
        Some(space.kind)
    }

    pub fn list(&mut self, cx: &mut Context<Self>) {
        let hub = self.code.read(cx).hub.clone();
        let project = self.project;
        ask(
            &hub,
            project,
            WorkOp::List,
            cx,
            move |this, result, _, cx| {
                // The window went to another project, and the answer for that one comes.
                if this.project != project {
                    return;
                }
                this.listed = true;
                match result {
                    Ok(WorkReply::List { spaces }) => this.spaces = spaces,
                    Ok(_) => this.code.update(cx, |code, cx| code.fail(odd(), cx)),
                    Err(why) => this.code.update(cx, |code, cx| code.fail(why, cx)),
                }
                cx.notify();
            },
        );
    }

    fn choose(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(if folder { "Add" } else { "Open" }.into()),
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
        let groups = groups(&self.spaces, examples).map(|(title, spaces)| {
            let cards = spaces.iter().map(|s| {
                let off = !hub.read(cx).allows(&s.id);
                space_card(&self.code, s, off)
            });
            let cards: Vec<AnyElement> = cards.collect();
            (title, cards)
        });
        let new = self.code.clone();
        let shown = groups
            .into_iter()
            .filter(|(title, cards)| !cards.is_empty() || (*title == "Yours" && self.listed));
        let shown: Vec<AnyElement> = shown
            .map(|(title, cards)| group(title, cards, examples))
            .collect();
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
                        .child(ghost_button(
                            "add-folder",
                            Some(IconName::FolderOpen),
                            "Add folder\u{2026}",
                            cx.listener(|this, _, window, cx| this.choose(true, window, cx)),
                        ))
                        .child(kit::text_button(
                            "open-package",
                            kit::ButtonStyle::Ghost,
                            tone::icon("package"),
                            "Open package\u{2026}",
                            cx.listener(|this, _, window, cx| this.choose(false, window, cx)),
                        ))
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

fn group(title: &'static str, cards: Vec<AnyElement>, examples: bool) -> AnyElement {
    let none = cards.is_empty();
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
        .when(none, |this| {
            this.child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(theme::text_faint())
                    .child(match examples {
                        true => "Nothing yet. Create a space in a folder of its own, clone an example, or add a folder.",
                        false => "Nothing yet. Create a space in a folder of its own, or add a folder.",
                    }),
            )
        })
        .child(div().flex().flex_wrap().gap_3().children(cards))
        .into_any_element()
}

/// Why a space does not open: the switches of the settings say so.
const OFF: &str = "Off in the settings";

/// Does the Open button of a space work? One that does not read can still be mended in the editor,
/// and not from a package.
pub fn opens(s: &Listed, off: bool) -> bool {
    !off && (s.error.is_none() || s.editable)
}

/// Does this space run from the folder in which it is written? A published one never changes.
pub fn is_dev(kind: Kind) -> bool {
    matches!(kind, Kind::Project | Kind::Mine | Kind::Added)
}

pub fn dev_badge() -> impl IntoElement {
    kit::badge("dev", theme::warning())
}

fn space_card(code: &Entity<Code>, s: &Listed, off: bool) -> AnyElement {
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
    let own = own_project(kind);
    let reads = !broken || s.editable;
    let opens = opens(s, off);
    let ink = |colour| if off { theme::text_faint() } else { colour };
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
                .line_clamp(2)
                .text_ellipsis()
                .child(s.error.clone().unwrap_or_else(|| s.description.clone())),
        )
        .child(
            div()
                .flex()
                .items_center()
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
                .child(kit::ghost_button_if(
                    id("open"),
                    None,
                    "Open",
                    opens,
                    if off {
                        OFF
                    } else {
                        "The package does not read"
                    },
                    act(code, s, move |code, path, name, window, cx| match broken {
                        true => code.edit(kind, name.into(), path, window, cx),
                        false => code.open(path, false, window, cx),
                    }),
                ))
                .when(reads, |row| {
                    row.child(icon_button(
                        id("code"),
                        named("code"),
                        match (own, s.editable) {
                            (true, _) => "Edit as a project",
                            (false, true) => "Edit code",
                            (false, false) => "See the code",
                        },
                        false,
                        act(code, s, move |code, path, name, window, cx| {
                            code.edit(kind, name.into(), path, window, cx)
                        }),
                    ))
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
                        act(code, s, |code, path, name, _, cx| {
                            code.publish_card(name, path, cx)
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
                    true => code.edit(kind, name.clone(), path.clone(), window, cx),
                    false => code.open(path.clone(), false, window, cx),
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
    fn each_space_is_in_one_group() {
        let all = [
            Kind::Example,
            Kind::Mine,
            Kind::Project,
            Kind::Added,
            Kind::Package,
        ]
        .map(listed);
        let sizes = groups(&all, true).map(|(title, spaces)| (title, spaces.len()));
        let expected = [
            ("This project", 1),
            ("Yours", 2),
            ("Registry", 1),
            ("Examples", 1),
        ];
        assert_eq!(sizes, expected);
    }

    #[test]
    fn the_examples_are_there_only_when_asked_for() {
        let all = [listed(Kind::Mine), listed(Kind::Example)];
        let sizes = |examples| groups(&all, examples).map(|(_, spaces)| spaces.len());
        assert_eq!(sizes(false), [0, 1, 0, 0]);
        assert_eq!(sizes(true), [0, 1, 0, 1]);
    }
}
