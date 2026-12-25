//! The window's half of spaces: one hub for the window, the entity that both rail modes draw, and
//! what the host has to know of the window.
//!
//! Spaces run on this machine, so everything here goes to the local host, whichever host serves the
//! project in front.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Window};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::spaces::{Event, InstanceId, Look, LookAgent, SpacesEvent, SpacesRequest};

use super::{AppState, HostRef};
use crate::state::RailMode;
use crate::state::settings::{Status, Tier};
use crate::state::windows::WindowRegistry;
use crate::ui::spaces::docks::Docked;
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::shell::Shell;

/// What one window holds of spaces. Empty until the window first needs them.
#[derive(Default)]
pub struct SpacesState {
    hub: Option<Entity<Hub>>,
    /// The way into the loop of the hub.
    events: Option<flume::Sender<Event>>,
    shell: Option<Entity<Shell>>,
    /// The panels of spaces in the docks of the window, by the key of the panel.
    pub(crate) docked: HashMap<String, Docked>,
    /// What the host heard last.
    look: Option<Look>,
}

impl SpacesState {
    pub fn hub(&self) -> Option<&Entity<Hub>> {
        self.hub.as_ref()
    }

    pub fn shell(&self) -> Option<&Entity<Shell>> {
        self.shell.as_ref()
    }
}

impl AppState {
    /// The open spaces of this window. The first call makes the hub.
    pub fn spaces_hub(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Hub> {
        if let Some(hub) = &self.spaces.hub {
            return hub.clone();
        }
        let out = self.bus.local_sender();
        let send = Rc::new(move |request| {
            out.send(Message::Spaces(SpacesRequest::Engine {
                request: Box::new(request),
            }))
        });
        let (tx, rx) = flume::unbounded();
        let hub = cx.new(|cx| Hub::connected(send, rx, window, cx));
        self.spaces.events = Some(tx);
        self.spaces.hub = Some(hub.clone());
        self.tell_spaces(cx);
        hub
    }

    /// What both rail modes draw. The first call makes it.
    pub fn spaces_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Shell> {
        if let Some(shell) = &self.spaces.shell {
            return shell.clone();
        }
        let hub = self.spaces_hub(window, cx);
        let app = cx.entity();
        let shell = cx.new(|cx| Shell::new(app, hub, window, cx));
        self.spaces.shell = Some(shell.clone());
        shell
    }

    /// Run a space under a project and show it in the Space IDE. When that project is not in front,
    /// the space only opens, and a toast says so.
    pub fn show_space(
        &mut self,
        path: String,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.spaces_hub(window, cx);
        let shell = self.spaces_shell(window, cx);
        let front = hub.read(cx).project();
        let owner = WindowRegistry::read(cx).project_of(project);
        // The window may have opened it under the project that owns this workspace.
        let known = [project, owner]
            .into_iter()
            .find(|id| hub.read(cx).find(&path, Some(*id), cx).is_some());
        let under = Some(known.unwrap_or(project));
        if front == Some(owner) {
            hub.update(cx, |hub, cx| hub.open(path, under, window, cx));
            shell.update(cx, |shell, cx| shell.to_space(cx));
            // The user may have hidden one of the two modes.
            let shown = [RailMode::SPACE_IDE, RailMode::SPACES];
            if let Some(mode) = shown.into_iter().find(|mode| self.mode_enabled(*mode, cx)) {
                self.set_rail_mode(mode, cx);
            }
            return;
        }
        let before = hub.read(cx).active;
        let name = hub.update(cx, |hub, cx| {
            let view = hub.open(path, under, window, cx);
            // The user looks at another project, so the space in front stays.
            hub.active = before.or(hub.active);
            view.read(cx).name()
        });
        let of = WindowRegistry::read(cx)
            .project(owner)
            .map(|p| p.record.name.clone())
            .unwrap_or_else(|| "another project".into());
        self.toast(
            Status::Ok,
            &format!("An agent opened the space {name} in {of}."),
            cx,
        );
    }

    /// The open spaces that run under this project. One of a linked workspace counts for the project
    /// that owns it, unless the window holds the workspace too. `None` is for the spaces that run under
    /// no project of this window.
    fn spaces_of(&self, project: Option<ProjectId>, cx: &App) -> Vec<InstanceId> {
        let Some(hub) = &self.spaces.hub else {
            return Vec::new();
        };
        let registry = WindowRegistry::read(cx);
        let holder = |id: ProjectId| {
            let held = [id, registry.project_of(id)];
            held.into_iter().find(|id| self.projects.contains_key(id))
        };
        let open = hub.read(cx).open.iter();
        open.filter(|(_, view)| view.read(cx).project.and_then(holder) == project)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The files with changes in the Space IDE that closing this project loses.
    pub(super) fn unsaved_space_files(&self, project: Option<ProjectId>, cx: &App) -> usize {
        let Some(hub) = &self.spaces.hub else {
            return 0;
        };
        let hub = hub.read(cx);
        let open = self.spaces_of(project, cx).into_iter();
        open.map(|id| hub.unsaved(id)).sum()
    }

    /// The project leaves the window, and its spaces end with their programs.
    pub(super) fn close_spaces_of(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        let open = self.spaces_of(Some(project), cx);
        if let Some(hub) = &self.spaces.hub {
            hub.update(cx, |hub, cx| {
                open.into_iter().for_each(|id| hub.close_now(id, cx));
            });
        }
    }

    /// A message of the host about spaces.
    pub(super) fn apply_spaces(&mut self, event: SpacesEvent, cx: &mut Context<Self>) {
        match event {
            // The loop of the hub takes it, some events for each frame.
            SpacesEvent::Engine { event } => {
                if let Some(events) = &self.spaces.events {
                    let _ = events.send(*event);
                }
            }
            // To open a space takes the window, and a message comes without one.
            SpacesEvent::Show { path, project } => {
                let (app, id) = (cx.entity(), self.window_id);
                cx.defer(move |cx| {
                    let window = cx.windows().into_iter().find(|w| w.window_id() == id);
                    let shown = window.map(|window| {
                        window.update(cx, |_, window, cx| {
                            app.update(cx, |app, cx| app.show_space(path, project, window, cx))
                        })
                    });
                    if !matches!(shown, Some(Ok(()))) {
                        tracing::warn!("a space was not shown: its window is gone");
                    }
                });
            }
        }
    }

    /// The keys of the panels of spaces that the docks show now.
    pub fn space_panels(&self, cx: &App) -> Vec<String> {
        let keys = self.spaces.docked.keys();
        keys.filter(|key| self.ext_open_here(key, cx))
            .cloned()
            .collect()
    }

    /// Before each frame: make what a mode of spaces draws, and tell the host and the hub what the
    /// window shows.
    pub(super) fn settle_spaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.workbench.rail_mode;
        if mode == RailMode::SPACES || mode == RailMode::SPACE_IDE {
            let shell = self.spaces_shell(window, cx);
            let ide = mode == RailMode::SPACE_IDE;
            shell.update(cx, |shell, cx| shell.enter(ide, window, cx));
        }
        self.tell_spaces(cx);
    }

    /// Tell the hub and the host what the window shows, when it is not what they know.
    fn tell_spaces(&mut self, cx: &mut Context<Self>) {
        let Some(hub) = self.spaces.hub.clone() else {
            return;
        };
        let root = self.project(cx);
        let look = Look {
            // A linked workspace shows the tasks of the project that owns it.
            project: root.map(|id| WindowRegistry::read(cx).project_of(id)),
            agents: root
                .and_then(|id| self.held_project(id))
                .map(|open| {
                    let agents = open.work.agents.iter();
                    agents
                        .map(|a| LookAgent {
                            id: a.id,
                            activity: a.activity,
                            model: a.model.clone(),
                            context_percent: a.context_pct.min(100),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        let rules = &self.workbench.settings.host.spaces;
        let examples = self.offers(Tier::Dev);
        hub.update(cx, |hub, cx| hub.follow(look.project, rules, examples, cx));
        if self.spaces.look.as_ref() != Some(&look) {
            self.spaces.look = Some(look.clone());
            let look = Message::Spaces(SpacesRequest::Look { look });
            self.bus.send_to(HostRef::Local, look);
        }
    }
}
