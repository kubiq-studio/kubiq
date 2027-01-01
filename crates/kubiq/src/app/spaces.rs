//! The window's half of spaces: one hub for the window, the entity that the rail mode draws, the
//! project in which a space is written, and what the host has to know of the window.
//!
//! Spaces run on this machine, so everything here goes to the local host, whichever host serves the
//! project in front.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Window};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::{CatalogueModel, Message};
use kubiq_proto::spaces::{Event, InstanceId, Look, LookAgent, SpacesEvent, SpacesRequest};
use kubiq_proto::work::AgentId;
use kubiq_spaces::work::{WorkOp, WorkReply, of_project};

use super::explorer::relative_to_root;
use super::{AppState, HostRef};
use crate::state::RailMode;
use crate::state::nav::{Destination, Locus, View};
use crate::state::settings::{Status, Tier};
use crate::state::windows::WindowRegistry;
use crate::ui::spaces::agent;
use crate::ui::spaces::checks::{Checks, Go};
use crate::ui::spaces::docks::Docked;
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::setup::Probe;
use crate::ui::spaces::shell::Shell;
use crate::ui::spaces::view::{OpenFile, OpenLink, SpaceView};

/// What one window holds of spaces. Empty until the window first needs them.
#[derive(Default)]
pub struct SpacesState {
    hub: Option<Entity<Hub>>,
    /// The way into the loop of the hub.
    events: Option<flume::Sender<Event>>,
    shell: Option<Entity<Shell>>,
    /// The panels of spaces in the docks of the window, by the key of the panel.
    pub(crate) docked: HashMap<String, Docked>,
    /// The problems and the tests of each space that has its Checks tab open.
    pub(crate) checks: HashMap<InstanceId, Entity<Checks>>,
    /// A dialog of the spaces is in front.
    pub(crate) asking: bool,
    /// The space whose folder is on its way into the catalogue, to be written there as a project.
    pub(super) editing: Option<Editing>,
    /// A project that opens for its space. What it remembers says another mode, and comes later.
    pub(super) arriving: Option<ProjectId>,
    /// What the host heard last.
    look: Option<Look>,
    /// The agents that a space starts and that have not come yet. `true` for a headless one.
    pub(super) agents: HashMap<AgentId, bool>,
}

/// A space that is to be written in the project of its own folder.
pub(crate) struct Editing {
    name: String,
    path: String,
    /// Open the new-agent dialog when the project is there.
    ask: bool,
}

impl SpacesState {
    pub fn hub(&self) -> Option<&Entity<Hub>> {
        self.hub.as_ref()
    }

    pub fn shell(&self) -> Option<&Entity<Shell>> {
        self.shell.as_ref()
    }

    /// Did the Checks tab of this space show already?
    pub fn has_checks(&self, instance: InstanceId) -> bool {
        self.checks.contains_key(&instance)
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
        let out = self.bus.local_sender();
        let probe: Probe = Rc::new(move |agent_type, account| {
            out.send(Message::ListHarnessCatalogue {
                agent_type,
                account,
            })
        });
        let app = cx.weak_entity();
        let files: OpenFile = Rc::new(move |project, path, line, cx| {
            let done = app.update(cx, |app, cx| {
                let Some(project) = project.or_else(|| app.project(cx)) else {
                    return false;
                };
                let mut to = Destination::new(project, View::Ide { key: path });
                to.locus = line.map(|line| Locus::Line { line });
                app.navigate(to, cx);
                true
            });
            done.unwrap_or(true)
        });
        let app = cx.weak_entity();
        let links: OpenLink = Rc::new(move |instance, url, cx| {
            let done = app.update(cx, |app, cx| {
                // The dialog of the user stays.
                let free = app.workbench.file_dialog.is_none();
                if free {
                    app.open_space_link(instance, url, cx);
                }
                free
            });
            done.unwrap_or(true)
        });
        let hub = cx.new(|cx| Hub::connected(send, rx, window, cx));
        hub.update(cx, |hub, _| {
            hub.probe = Some(probe);
            hub.files = Some(files);
            hub.links = Some(links);
        });
        self.spaces.events = Some(tx);
        self.spaces.hub = Some(hub.clone());
        self.tell_spaces(cx);
        hub
    }

    /// What the rail mode draws. The first call makes it.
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

    /// Show the files of a space in the IDE, in the project that holds them. A space that is in no
    /// project becomes one (`D314`). An agent that starts there works in the folder, so its sandbox
    /// lets it write the files.
    pub fn edit_space(&mut self, name: String, path: String, ask: bool, cx: &mut Context<Self>) {
        let known = self.project_around(&path, cx);
        let editing = Editing { name, path, ask };
        if let Some((id, _)) = known {
            return self.arrive_at_space(editing, id, cx);
        }
        let add = Message::AddProject {
            path: editing.path.clone(),
            name: Some(editing.name.clone()),
            colour: None,
            custom_colour: None,
            temporary: false,
            storage: Default::default(),
            runs_on: None,
        };
        self.spaces.editing = Some(editing);
        // Spaces are on this machine, whichever host serves the project in front.
        self.bus.send_to(HostRef::Local, add);
        cx.notify();
    }

    /// The innermost project of this machine that has this space as its own, and the path in it. A
    /// space in another folder of a project is not one, and the tools refuse it there.
    fn project_around(&self, path: &str, cx: &App) -> Option<(ProjectId, String)> {
        WindowRegistry::read(cx)
            .all()
            .filter(|p| self.is_local(p.record.id))
            .filter_map(|p| {
                let rel = relative_to_root(Path::new(path), &p.record.path)?;
                of_project(&rel).then_some((p.record.id, rel))
            })
            .min_by_key(|(_, rel)| rel.len())
    }

    /// The project that `edit_space` asked for, when this new one is it.
    pub(super) fn editing_at(&mut self, root: &str) -> Option<Editing> {
        self.spaces.editing.take_if(|editing| {
            relative_to_root(Path::new(&editing.path), root).as_deref() == Some("")
        })
    }

    /// The project of a space is in the catalogue: go there, and show the code of the space in the
    /// IDE. The space runs in a tab beside it.
    pub(super) fn arrive_at_space(
        &mut self,
        editing: Editing,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) {
        if !self.projects.contains_key(&project) {
            self.spaces.arriving = Some(project);
        }
        self.take_project(project, cx);
        if self.project(cx) != Some(project) {
            self.spaces.arriving = None;
            return;
        }
        self.with_window(cx, move |app, window, cx| {
            app.set_rail_mode(RailMode::IDE, cx);
            app.spaces_shell(window, cx);
            app.tell_spaces(cx);
            app.open_space_code(editing.path.clone(), window, cx);
            if editing.ask {
                agent::ask(app, &editing.name, &editing.path, window, cx);
            }
        });
    }

    /// Run the space at `path` under the project in front, behind the module that it starts with.
    fn open_space_code(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.spaces_hub(window, cx);
        let app = cx.weak_entity();
        hub.update(cx, |hub, cx| {
            let project = hub.project();
            hub.open(path.clone(), project, window, cx);
            // The user asked for the code.
            hub.raise = None;
            let op = WorkOp::Files { path: path.clone() };
            hub.ask(project, op, move |answer, _, cx| {
                let entry = match answer {
                    Ok(WorkReply::Files(files)) => files.entry,
                    _ => None,
                };
                let file = Path::new(&path).join(entry.as_deref().unwrap_or("space.toml"));
                let _ = app.update(cx, |app, cx| app.open_path_at(&file, None, cx));
            });
        });
    }

    /// Is this the folder of a space that is written in the project in front?
    pub(crate) fn writes_space(&self, path: &str, cx: &App) -> bool {
        let root = self.project(cx).filter(|id| self.is_local(*id));
        let root = root.and_then(|id| WindowRegistry::read(cx).project(id));
        root.is_some_and(|p| {
            relative_to_root(Path::new(path), &p.record.path).is_some_and(|rel| of_project(&rel))
        })
    }

    /// Are the files of this project on this machine, where the spaces run?
    fn is_local(&self, project: ProjectId) -> bool {
        self.bus.host_of_project(project) == HostRef::Local && !self.bus.is_pinned(project)
    }

    /// Escape on a dialog of the spaces.
    pub(super) fn cancel_space_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(shell) = &self.spaces.shell {
            let code = shell.read(cx).code.clone();
            code.update(cx, |code, cx| code.cancel(cx));
        }
    }

    /// Start an agent on a space. An agent may write only in the project that it starts in, so a
    /// space of another project is shown there first, and one of no project becomes its own.
    pub fn ask_space_agent(
        &mut self,
        name: String,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.writes_space(&path, cx) {
            true => agent::ask(self, &name, &path, window, cx),
            false => match self.project_around(&path, cx) {
                Some((project, _)) => {
                    let ask = true;
                    self.arrive_at_space(Editing { name, path, ask }, project, cx)
                }
                None => self.edit_space(name, path, true, cx),
            },
        }
    }

    /// Do what takes the window, after a message that came without one.
    fn with_window(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (app, id) = (cx.entity(), self.window_id);
        cx.defer(move |cx| {
            let window = cx.windows().into_iter().find(|w| w.window_id() == id);
            let done = window.map(|window| {
                window.update(cx, |_, window, cx| {
                    app.update(cx, |app, cx| act(app, window, cx))
                })
            });
            if !matches!(done, Some(Ok(()))) {
                tracing::warn!("a space was not shown: its window is gone");
            }
        });
    }

    /// Run a space under a project and show it. When that project is not in front,
    /// the space only opens, and a toast says so. A space of the application comes to the front
    /// whichever project is there: at once when it is open, and else when its manifest is read.
    pub fn show_space(
        &mut self,
        path: String,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.spaces_hub(window, cx);
        self.spaces_shell(window, cx);
        let owner = WindowRegistry::read(cx).project_of(project);
        // The window may have opened it under the project that owns this workspace. One of another
        // workspace is not the agent's: the host lets it reach only these two.
        let of_agent = |view: &SpaceView| {
            view.is_app() || view.project.is_some_and(|id| id == project || id == owner)
        };
        let known = hub.read(cx).find(&path, Some(project), cx);
        let known = known.filter(|(_, view)| of_agent(view.read(cx)));
        let (here, name) = hub.update(cx, |hub, cx| {
            let view = match known {
                Some((id, view)) => {
                    hub.show(id, cx);
                    view
                }
                None => hub.start(path, Some(project), window, cx),
            };
            let view = view.read(cx);
            (hub.here(view, cx), view.name())
        });
        if here {
            // The user may have hidden the mode.
            if self.mode_enabled(RailMode::SPACES, cx) {
                self.set_rail_mode(RailMode::SPACES, cx);
            }
            return;
        }
        let of = WindowRegistry::read(cx)
            .project(owner)
            .map(|p| p.record.name.clone())
            .unwrap_or_else(|| "another project".into());
        self.toast(
            Status::Ok,
            &format!("Space opened by an agent in {of}: {name}."),
            cx,
        );
    }

    /// Show a space that runs, whichever project it runs under. That project comes to the front.
    pub fn go_to_space(
        &mut self,
        instance: InstanceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.spaces_hub(window, cx);
        let open = hub.read(cx).open.iter().find(|(id, _)| *id == instance);
        let Some(view) = open.map(|(_, view)| view.clone()) else {
            return;
        };
        if !hub.read(cx).here(view.read(cx), cx) {
            // The window can show another workspace of the project than the one it runs under.
            let of = view.read(cx).project;
            let registry = WindowRegistry::read(cx);
            let shown = of.and_then(|of| registry.shown_root(self.window_id, of));
            let Some(project) = shown else {
                return;
            };
            self.activate_project(project, cx);
            // The hub hears of the new project here, and not with the next frame.
            self.tell_spaces(cx);
            self.set_rail_mode(RailMode::SPACES, cx);
        }
        hub.update(cx, |hub, cx| hub.show(instance, cx));
    }

    /// Escape, or a click elsewhere: put the menu of a space away. `false` when none is open.
    pub(super) fn close_space_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let front = self.spaces.hub.as_ref().map(|hub| hub.read(cx));
        let open = front.into_iter().flat_map(|hub| &hub.open);
        let open = open.map(|(_, view)| view).find(|view| view.read(cx).menu);
        let Some(view) = open.cloned() else {
            return false;
        };
        view.update(cx, |view, cx| {
            view.menu = false;
            cx.notify();
        });
        true
    }

    /// The project of this window that holds this one: itself, the project that owns it, or else a
    /// workspace of the same project.
    fn holder_of(&self, project: ProjectId, cx: &App) -> Option<ProjectId> {
        let registry = WindowRegistry::read(cx);
        let owner = registry.project_of(project);
        let held = [project, owner].into_iter();
        let mut other = self.projects.keys().copied().collect::<Vec<_>>();
        other.retain(|id| registry.project_of(*id) == owner);
        other.sort();
        held.chain(other).find(|id| self.projects.contains_key(id))
    }

    /// The open spaces that run under this project. One of a linked workspace counts for the project
    /// that owns it, unless the window holds the workspace too. `None` is for the spaces that run under
    /// no project of this window, as those of the application do.
    fn spaces_of(&self, project: Option<ProjectId>, cx: &App) -> Vec<InstanceId> {
        let Some(hub) = &self.spaces.hub else {
            return Vec::new();
        };
        let holder = |id| self.holder_of(id, cx);
        let open = hub.read(cx).open.iter();
        open.filter(|(_, view)| view.read(cx).project.and_then(holder) == project)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The project leaves the window, and its spaces end with their programs.
    pub(super) fn close_spaces_of(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        let open = self.spaces_of(Some(project), cx);
        if let Some(hub) = &self.spaces.hub {
            hub.update(cx, |hub, cx| {
                open.into_iter().for_each(|id| hub.close(id, cx));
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
                self.with_window(cx, move |app, window, cx| {
                    app.show_space(path, project, window, cx)
                });
            }
            SpacesEvent::Agent { agent, headless } => {
                self.spaces.agents.insert(agent, headless);
            }
            // As the × of its tab. The docks follow the hub.
            SpacesEvent::Stop { instance } => {
                if let Some(hub) = &self.spaces.hub {
                    hub.update(cx, |hub, cx| hub.close(instance, cx));
                }
            }
            SpacesEvent::Picture {
                ticket,
                instance,
                view,
                max,
            } => self.with_window(cx, move |app, window, cx| {
                app.picture_space(ticket, instance, view, max, window, cx)
            }),
        }
    }

    /// The models of a harness, for a space whose dialog waits for them.
    pub(super) fn tell_spaces_models(
        &mut self,
        harness: &str,
        account: Option<&str>,
        models: &[CatalogueModel],
        cx: &mut Context<Self>,
    ) {
        let hub = self.spaces.hub.as_ref();
        let views = hub.map(|hub| hub.read(cx).open.clone()).unwrap_or_default();
        for (_, view) in views {
            view.update(cx, |view, cx| {
                view.take_models(harness, account, models, cx)
            });
        }
    }

    /// The keys of the panels of spaces that the docks show now.
    pub fn space_panels(&self, cx: &App) -> Vec<String> {
        let keys = self.spaces.docked.keys();
        keys.filter(|key| self.ext_open_here(key, cx))
            .cloned()
            .collect()
    }

    /// Before each frame: make what the mode of spaces draws, and tell the host and the hub what the
    /// window shows.
    pub(super) fn settle_spaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.workbench.rail_mode;
        let shown = mode == RailMode::SPACES;
        if shown {
            self.spaces_shell(window, cx);
        }
        if let Some(shell) = self.spaces.shell.clone() {
            shell.update(cx, |shell, cx| shell.enter(shown, cx));
            self.spaces.asking = shell.read(cx).code.read(cx).asks();
        }
        self.settle_checks(window, cx);
        self.tell_spaces(cx);
    }

    /// Make what the Checks tab of the developer tools shows, and let it go with its space.
    fn settle_checks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hub) = self.spaces.hub.clone() else {
            return;
        };
        let open: Vec<InstanceId> = hub.read(cx).open.iter().map(|(id, _)| *id).collect();
        self.spaces.checks.retain(|id, _| open.contains(id));
        let shown = self.spaces.docked.values();
        let wanted = shown.filter_map(|docked| Some((docked.clone(), docked.checks(cx)?)));
        for (docked, space) in wanted.collect::<Vec<_>>() {
            let id = space.read(cx).instance;
            if let Some(checks) = self.spaces.checks.get(&id) {
                docked.take_checks(checks, cx);
                continue;
            }
            let checks = cx.new(|cx| Checks::new(hub.clone(), space, window, cx));
            cx.subscribe(&checks, |app, checks, go: &Go, cx| {
                let folder = checks.read(cx).space().read(cx).path.clone();
                let line = Locus::Line { line: go.line };
                app.open_path_at(&Path::new(&folder).join(&go.path), Some(line), cx);
            })
            .detach();
            docked.take_checks(&checks, cx);
            self.spaces.checks.insert(id, checks);
        }
    }

    /// The spaces of a window work on these: its projects of this machine with their folders, and
    /// the files that its editors did not save.
    fn space_files(&self, cx: &App) -> (Vec<(ProjectId, String)>, BTreeSet<PathBuf>) {
        let registry = WindowRegistry::read(cx);
        let mut folders = Vec::new();
        let mut unsaved = BTreeSet::new();
        for (id, open) in &self.projects {
            let known = registry.project(*id).filter(|_| self.is_local(*id));
            let Some(folder) = known.map(|p| p.record.path.clone()) else {
                continue;
            };
            let files = open.editor.open.iter();
            let dirty = files.filter(|file| self.file_unsaved(*id, file, cx));
            unsaved.extend(dirty.map(|file| Path::new(&folder).join(&file.path)));
            folders.push((*id, folder));
        }
        folders.sort_by(|a, b| a.1.cmp(&b.1));
        (folders, unsaved)
    }

    /// The roots of this machine that the window holds, `front` first.
    fn roots_for_spaces(&self, front: Option<ProjectId>) -> Vec<ProjectId> {
        let mut open: Vec<ProjectId> = self.projects.keys().copied().collect();
        open.retain(|id| self.is_local(*id));
        open.sort_by_key(|id| (Some(*id) != front, *id));
        open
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
            session: Some(self.session),
            open: self.roots_for_spaces(root),
        };
        let rules = &self.workbench.settings.host.spaces;
        let examples = self.offers(Tier::Dev);
        let beside = look
            .project
            .filter(|id| self.is_local(*id))
            .and_then(|id| WindowRegistry::read(cx).project(id))
            .and_then(|p| Path::new(&p.record.path).parent())
            .map(|folder| folder.to_string_lossy().into_owned());
        let (folders, unsaved) = self.space_files(cx);
        hub.update(cx, |hub, cx| {
            hub.beside = beside;
            hub.unsaved = unsaved;
            if hub.projects != folders {
                hub.projects = folders;
                cx.notify();
            }
            hub.follow(look.project, rules, examples, cx)
        });
        if self.spaces.look.as_ref() != Some(&look) {
            self.spaces.look = Some(look.clone());
            let look = Message::Spaces(SpacesRequest::Look { look });
            self.bus.send_to(HostRef::Local, look);
        }
    }
}
