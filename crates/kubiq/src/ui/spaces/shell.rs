//! What the two rail modes of spaces draw: the list of spaces, the open ones as tabs, and the space
//! in front. In the Space IDE its source stands beside it.
//!
//! Both modes draw one [`Shell`], so a switch between them keeps what is open and what is in front.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::proto::InstanceId;

use crate::app::AppState;
use crate::state::RailMode;
use crate::state::windows::WindowRegistry;
use crate::theme::{self, Family, Role};
use crate::ui::kit::icon_button;
use crate::ui::spaces::code::{self, Code, Did};
use crate::ui::spaces::docks::Docks;
use crate::ui::spaces::editor::dot;
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::library::Library;
use crate::ui::spaces::running::Running;
use crate::ui::spaces::view::{Phase, SpaceView};
use crate::ui::spaces::{agent, tone};

/// The centre of both modes. [`AppState::settle_spaces`] makes the shell before the frame.
pub fn centre(app: &AppState, _: &mut Window, _: &mut Context<AppState>) -> AnyElement {
    div()
        .size_full()
        .children(app.spaces.shell().cloned())
        .into_any_element()
}

pub struct Shell {
    app: WeakEntity<AppState>,
    hub: Entity<Hub>,
    /// Keeps the panels of the space in front in the docks of the window.
    _docks: Entity<Docks>,
    /// The space in front, with its source beside it in the Space IDE.
    pub code: Entity<Code>,
    pub library: Entity<Library>,
    running: Entity<Running>,
    place: Place,
    /// The Space IDE is on the screen, and not Spaces.
    ide: bool,
}

/// What is in front.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// The spaces that can be opened.
    Home,
    /// The spaces that run, with what they cost.
    Running,
    Space,
}

impl Shell {
    pub fn new(
        app: Entity<AppState>,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&hub, |this: &mut Shell, hub, cx| {
            if this.place == Place::Space && hub.read(cx).open.is_empty() {
                this.place = Place::Home;
            }
            cx.notify();
        })
        .detach();
        let docks = cx.new(|cx| Docks::new(&app, &hub, cx));
        let shell = cx.weak_entity();
        let running = cx.new(|cx| {
            let open = move |id, _: &mut Window, cx: &mut App| {
                let _ = shell.update(cx, |shell, cx| shell.show(id, cx));
            };
            Running::new(hub.clone(), Rc::new(open), cx)
        });
        let code = cx.new(|cx| Code::new(hub.clone(), window, cx));
        cx.observe(&code, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&code, window, |shell, _, did, window, cx| match did {
            Did::Opened { code } => {
                shell.to_space(cx);
                if *code {
                    shell.go(RailMode::SPACE_IDE, cx);
                }
            }
            Did::Listed => {}
            Did::Agent { name, path } => {
                let _ = shell.app.update(cx, |app, cx| {
                    agent::ask(app, name, path, window, cx);
                });
            }
        })
        .detach();
        let library = cx.new(|cx| Library::new(code.clone(), cx));
        Shell {
            app: app.downgrade(),
            hub,
            _docks: docks,
            code,
            library,
            running,
            place: Place::Home,
            ide: false,
        }
    }

    pub fn place(&self) -> Place {
        self.place
    }

    /// One of the two modes is on the screen.
    pub fn enter(&mut self, ide: bool, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.ide, ide) != ide {
            self.code
                .update(cx, |code, cx| code.set_ide(ide, window, cx));
            cx.notify();
        }
    }

    /// Show the space that is in front, and not a list.
    pub fn to_space(&mut self, cx: &mut Context<Self>) {
        self.place = Place::Space;
        cx.notify();
    }

    /// Bring a space that is open to the front.
    fn show(&mut self, id: InstanceId, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| {
            hub.active = Some(id);
            cx.notify();
        });
        self.to_space(cx);
    }

    fn go(&self, mode: RailMode, cx: &mut Context<Self>) {
        let _ = self.app.update(cx, |app, cx| app.set_rail_mode(mode, cx));
    }

    /// The buttons at the end of the tabs, for the space in front.
    fn tools(&self, view: &Entity<SpaceView>, cx: &mut Context<Self>) -> AnyElement {
        let id = view.read(cx).instance;
        let shown = self.code.read(cx).shows(id);
        let unsaved = !shown && self.hub.read(cx).unsaved(id) > 0;
        let button = match self.ide {
            true => icon_button(
                "space-code",
                tone::icon("code").unwrap_or_else(|| Icon::new(IconName::File)),
                "Code",
                shown,
                cx.listener(move |this, _, window, cx| {
                    this.code
                        .update(cx, |code, cx| code.show(id, !shown, window, cx))
                }),
            ),
            false => icon_button(
                "space-edit",
                tone::icon("pencil").unwrap_or_else(|| Icon::new(IconName::File)),
                "Edit in the Space IDE",
                false,
                cx.listener(|this, _, _, cx| this.go(RailMode::SPACE_IDE, cx)),
            ),
        };
        div()
            .flex_none()
            .px_1()
            .flex()
            .items_center()
            .gap_1()
            .when(unsaved, |this| this.child(dot()))
            .child(button)
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let front = self
            .hub
            .read(cx)
            .front()
            .cloned()
            .filter(|_| self.place == Place::Space);
        let open = self.hub.read(cx).open.clone();
        let project = self.hub.read(cx).project();
        let tabs: Vec<AnyElement> = open
            .iter()
            .map(|(id, view)| {
                let of = elsewhere(view.read(cx), project, cx);
                tab(*id, view, of, front.as_ref() == Some(view), cx)
            })
            .collect();
        let tools = front.as_ref().map(|view| self.tools(view, cx));
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::app_bg())
            .when(!tabs.is_empty(), |this| {
                this.child(
                    div()
                        .h(px(34.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .bg(theme::pane_bg())
                        .border_b_1()
                        .border_color(theme::border())
                        .child(div().px_1().child(icon_button(
                            "spaces-home",
                            IconName::LayoutDashboard,
                            "All spaces",
                            self.place == Place::Home,
                            cx.listener(|this, _, _, cx| {
                                this.place = Place::Home;
                                this.library.update(cx, |library, cx| library.list(cx));
                                cx.notify();
                            }),
                        )))
                        .child(div().pr_1().child(icon_button(
                            "spaces-running",
                            tone::icon("activity").unwrap_or_else(|| Icon::new(IconName::Cpu)),
                            "Running spaces",
                            self.place == Place::Running,
                            cx.listener(|this, _, _, cx| {
                                this.place = Place::Running;
                                cx.notify();
                            }),
                        )))
                        .child(
                            div()
                                .id("space-tabs")
                                .h_full()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .overflow_x_scroll()
                                .children(tabs),
                        )
                        .children(tools),
                )
            })
            .children(code::notice(&self.code, cx))
            .child(div().flex_1().min_h(px(0.)).map(|this| match front {
                Some(_) => this.child(self.code.clone()),
                None if self.place == Place::Running => this.child(self.running.clone()),
                None => this.child(self.library.clone()),
            }))
            .children(code::overlay(&self.code, window, cx))
    }
}

/// The name of the project of a space, when it is not the one in front.
fn elsewhere(
    space: &SpaceView,
    front: Option<kubiq_proto::ids::ProjectId>,
    cx: &App,
) -> Option<String> {
    let project = space.project?;
    let registry = cx.try_global::<WindowRegistry>()?;
    let owner = registry.project_of(project);
    let other = Some(owner) != front;
    let known = registry.project(owner).filter(|_| other)?;
    Some(known.record.name.clone())
}

fn tab(
    id: InstanceId,
    view: &Entity<SpaceView>,
    project: Option<String>,
    front: bool,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let s = view.read(cx);
    let dot = match &s.phase {
        Phase::Crashed(_) => theme::danger(),
        Phase::Loading | Phase::Consent => theme::warning(),
        _ => theme::success(),
    };
    let name = s.name();
    div()
        .id(("space-tab", id as usize))
        .h_full()
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_b_2()
        .border_color(if front {
            theme::accent()
        } else {
            theme::transparent()
        })
        .when(front, |this| this.bg(theme::app_bg()))
        .cursor_pointer()
        .child(div().size(px(7.)).rounded_full().bg(dot))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(if front {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .child(name),
        )
        .children(project.map(|project| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(project)
        }))
        .child(
            div()
                .id(("space-close", id as usize))
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    Icon::new(IconName::Close)
                        .with_size(theme::icon_sm())
                        .text_color(theme::text_faint()),
                )
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Close the space").build(window, cx)
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.hub.update(cx, |hub, cx| hub.close(id, cx));
                })),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.show(id, cx)))
        .into_any_element()
}
