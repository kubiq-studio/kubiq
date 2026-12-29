//! What the rail mode of spaces draws in its first tab: the list of spaces, or the list of the ones
//! that run. A space that runs has a tab of its own beside it (`docks.rs`).

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled,
    WeakEntity, Window, div, px,
};

use kubiq_spaces::proto::InstanceId;

use crate::app::AppState;
use crate::theme;
use crate::ui::spaces::code::{self, Code, Did};
use crate::ui::spaces::docks::Docks;
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::library::{Library, ToRunning};
use crate::ui::spaces::running::{Running, ToHome};

/// The centre of the mode. [`AppState::settle_spaces`] makes the shell before the frame.
pub fn centre(app: &AppState, _: &mut Window, _: &mut Context<AppState>) -> AnyElement {
    div()
        .size_full()
        .children(app.spaces.shell().cloned())
        .into_any_element()
}

pub struct Shell {
    hub: Entity<Hub>,
    /// Keeps the tabs and the panels of the spaces in the docks of the window.
    _docks: Entity<Docks>,
    /// What the buttons of the spaces do, in this tab and in the tabs of the spaces.
    pub code: Entity<Code>,
    pub library: Entity<Library>,
    running: Entity<Running>,
    place: Place,
    /// The mode is on the screen.
    shown: bool,
    /// The open spaces that the list was read again for.
    sought: HashSet<InstanceId>,
}

/// What is in front.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// The spaces that can be opened.
    Home,
    /// The spaces that run, with what they cost.
    Running,
}

impl Shell {
    pub fn new(
        app: Entity<AppState>,
        hub: Entity<Hub>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&hub, |this: &mut Shell, hub, cx| {
            // A list of nothing has no way out for the user.
            if hub.read(cx).open.is_empty() {
                this.place = Place::Home;
            }
            this.mark(cx);
            cx.notify();
        })
        .detach();
        let docks = cx.new(|cx| Docks::new(&app, &hub, cx));
        let window_of = app.downgrade();
        let running = cx.new(|cx| {
            let open = move |id, window: &mut Window, cx: &mut App| {
                let _ = window_of.update(cx, |app, cx| app.go_to_space(id, window, cx));
            };
            Running::new(hub.clone(), Rc::new(open), cx)
        });
        cx.subscribe(&running, |this, _, _: &ToHome, cx| this.go(Place::Home, cx))
            .detach();
        let code = cx.new(|cx| Code::new(hub.clone(), window, cx));
        let app: WeakEntity<AppState> = app.downgrade();
        let drawer = app.clone();
        cx.observe(&code, move |_, _, cx| {
            // The window draws the dialogs, and the notice over the tab of a space.
            let _ = drawer.update(cx, |_, cx| cx.notify());
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&code, window, move |_, _, did, window, cx| match did {
            Did::Listed => {}
            Did::Project { name, path } => {
                let _ = app.update(cx, |app, cx| {
                    app.edit_space(name.clone(), path.clone(), false, cx)
                });
            }
            Did::Agent { name, path } => {
                let _ = app.update(cx, |app, cx| {
                    app.ask_space_agent(name.clone(), path.clone(), window, cx)
                });
            }
        })
        .detach();
        let library = cx.new(|cx| Library::new(code.clone(), cx));
        cx.observe(&library, |this, _, cx| this.mark(cx)).detach();
        cx.subscribe(&library, |this, _, _: &ToRunning, cx| {
            this.go(Place::Running, cx)
        })
        .detach();
        Shell {
            hub,
            _docks: docks,
            code,
            library,
            running,
            place: Place::Home,
            shown: false,
            sought: HashSet::new(),
        }
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn go(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        if place == Place::Home {
            self.library.update(cx, |library, cx| library.list(cx));
        }
        cx.notify();
    }

    /// The mode is on the screen, or not.
    pub fn enter(&mut self, shown: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.shown, shown) != shown && shown {
            self.library
                .update(cx, |library, cx| library.list_again(cx));
        }
    }

    /// Tell each open space whether its files are the user's to change. A space that the list lacks
    /// can be a new one of an agent, so the list is read again, once for each.
    fn mark(&mut self, cx: &mut Context<Self>) {
        let open = self.hub.read(cx).open.clone();
        self.sought.retain(|id| open.iter().any(|(o, _)| o == id));
        for (id, view) in open {
            if !self.library.read(cx).has(&view.read(cx).path) && self.sought.insert(id) {
                self.library.update(cx, |library, cx| library.list(cx));
            }
            let editable = self.library.read(cx).edits(&view.read(cx).path);
            if view.read(cx).editable != editable {
                view.update(cx, |view, cx| {
                    view.editable = editable;
                    cx.notify();
                });
            }
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.place {
            Place::Home => self.library.clone().into_any_element(),
            Place::Running => self.running.clone().into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::app_bg())
            .children(code::notice(&self.code, cx))
            .child(div().flex_1().min_h(px(0.)).child(page))
    }
}
