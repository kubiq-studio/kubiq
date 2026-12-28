//! What the spaces put in the docks of the Kubiq window: a tab for each space that runs, the panels
//! of the side regions of a space, and the developer tools.
//!
//! All of them are extension panels of the window, so the user moves and closes them as any other
//! panel. The tab of a space stands in the mode of spaces for every space of the window, and in the
//! IDE for the spaces of the project in front and those of the application. A space says in its
//! manifest on which side its tab opens. The panels of the layout of a script and the tools are those
//! of the space in front. The panels that a script opens itself (`layout.dock`) stand beside the tab of
//! their space in each mode.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::app::AppState;
use crate::ext::ids::{
    SPACE_AREA, SPACE_AREA_BOTTOM, SPACE_AREA_LEFT, SPACE_AREA_RIGHT, SPACE_BOTTOM, SPACE_CENTRE,
    SPACE_LEFT, SPACE_RIGHT, SPACE_TOOL,
};
use crate::ext::panel::{ExtPanelSpec, register as add_panel, spec_id};
use crate::ext::{Registry, SlotId};
use crate::state::windows::WindowRegistry;
use crate::state::{PanelKind, RailMode, Region as Side};
use crate::theme;
use crate::ui::dock::TabInfo;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Rgba, SharedString, Styled, Subscription, WeakEntity, Window, div, px,
};
use gpui_component::IconName;
use kubiq_spaces::manifest::Pane;
use kubiq_spaces::proto::{DockedPanel, InstanceId, Layout, LayoutChange, Panel, Region, Request};

use crate::ui::spaces::dev::{self, TOOLS, Tool};
use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::surface::{Chain, note, placed};
use crate::ui::spaces::view::{Phase, SpaceView};
use crate::ui::spaces::{code, tone};

/// The panels of one space in the docks. The rest stands in the space.
const MOST: usize = 8;

/// What one panel shows.
#[derive(Clone, PartialEq)]
enum Body {
    /// The space itself.
    Area,
    /// A panel of its script.
    Script(Panel),
    Tool(Tool),
}

/// One panel in a dock. The window has them by key in `SpacesState`, because an extension panel is
/// drawn by a plain function that knows only its key.
#[derive(Clone)]
pub struct Docked {
    docks: WeakEntity<Docks>,
    space: Entity<SpaceView>,
    view: Entity<DockPanel>,
}

impl Docked {
    /// The space whose tests and problems this panel shows.
    pub fn checks(&self, cx: &App) -> Option<Entity<SpaceView>> {
        let of = self.view.read(cx).body == Body::Tool(Tool::Checks);
        of.then(|| self.space.clone())
    }

    /// Does this panel show the panel `id` of the script of this space?
    pub fn shows(&self, space: &Entity<SpaceView>, id: &str, cx: &App) -> bool {
        let body = &self.view.read(cx).body;
        self.space == *space && matches!(body, Body::Script(panel) if panel.id == id)
    }
}

pub fn panel(reg: &mut Registry<ExtPanelSpec>) {
    for (id, home) in [
        (SPACE_LEFT, Side::Left),
        (SPACE_RIGHT, Side::Right),
        (SPACE_BOTTOM, Side::Bottom),
        (SPACE_CENTRE, Side::Centre),
        (SPACE_AREA, Side::Centre),
        (SPACE_AREA_LEFT, Side::Left),
        (SPACE_AREA_RIGHT, Side::Right),
        (SPACE_AREA_BOTTOM, Side::Bottom),
        (SPACE_TOOL, Side::Bottom),
    ] {
        add_panel(
            reg,
            ExtPanelSpec {
                id,
                title: |app, key, cx| tab(app, key, cx).label,
                render,
                closed: Some(closed),
                home,
            },
        );
    }
}

/// Is this the key of a panel of a space?
pub fn is_space(key: &str) -> bool {
    spec_id(key).starts_with("kubiq.space-")
}

/// Is this the key of the tab of a space in the centre?
pub fn is_centre_area(key: &str) -> bool {
    spec_id(key) == SPACE_AREA.0
}

fn pane_spec(pane: Pane) -> SlotId {
    match pane {
        Pane::Centre => SPACE_AREA,
        Pane::Left => SPACE_AREA_LEFT,
        Pane::Right => SPACE_AREA_RIGHT,
        Pane::Bottom => SPACE_AREA_BOTTOM,
    }
}

fn dock_spec(side: Pane) -> SlotId {
    match side {
        Pane::Centre => SPACE_CENTRE,
        Pane::Left => SPACE_LEFT,
        Pane::Right => SPACE_RIGHT,
        Pane::Bottom => SPACE_BOTTOM,
    }
}

fn gone() -> AnyElement {
    note("The space of this panel is closed.", IconName::Frame)
}

fn render(app: &AppState, key: &str, _: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(docked) = app.spaces.docked.get(key) else {
        return gone();
    };
    match &docked.view.read(cx).body {
        Body::Area => {
            let shell = app.spaces.shell().map(|shell| shell.read(cx).code.clone());
            let own = key.to_string();
            div()
                .size_full()
                .flex()
                .flex_col()
                .capture_any_mouse_down(cx.listener(move |app, _, _, cx| displayed(app, &own, cx)))
                .children(shell.and_then(|code| code::notice(&code, cx)))
                .child(div().flex_1().min_h(px(0.)).child(docked.space.clone()))
                .into_any_element()
        }
        Body::Tool(Tool::Checks) => {
            let id = docked.space.read(cx).instance;
            let checks = app.spaces.checks.get(&id).cloned();
            div().size_full().children(checks).into_any_element()
        }
        _ => div()
            .size_full()
            .child(docked.view.clone())
            .into_any_element(),
    }
}

/// The colour of the dot of a space: how its run goes.
fn dot(phase: &Phase) -> Rgba {
    match phase {
        Phase::Crashed(_) => theme::danger(),
        Phase::Loading | Phase::Consent => theme::warning(),
        Phase::Closed => theme::text_faint(),
        Phase::Ready => theme::success(),
    }
}

/// The name of the project of a space, when it is not the one in front.
fn elsewhere(app: &AppState, space: &SpaceView, cx: &App) -> Option<String> {
    let project = space.project?;
    let registry = cx.try_global::<WindowRegistry>()?;
    let owner = registry.project_of(project);
    let front = app.project(cx).map(|id| registry.project_of(id));
    let known = registry.project(owner).filter(|_| Some(owner) != front)?;
    Some(known.record.name.clone())
}

/// The tab of a panel of a space.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let Some(docked) = app.spaces.docked.get(key) else {
        return TabInfo {
            label: "Space".into(),
            ..TabInfo::default()
        };
    };
    let space = docked.space.read(cx);
    match &docked.view.read(cx).body {
        Body::Area => {
            let name = space.name();
            let project = elsewhere(app, space, cx);
            TabInfo {
                label: match &project {
                    Some(project) => format!("{name} \u{b7} {project}").into(),
                    None => name.into(),
                },
                icon: Some(space.icon()),
                dot_colour: Some(dot(&space.phase)),
                tooltip: Some(format!("{}: {}", space.phase.word().1, space.path).into()),
                ..TabInfo::default()
            }
        }
        Body::Script(panel) => {
            let title = match panel.title.is_empty() {
                true => &panel.id,
                false => &panel.title,
            };
            let badge = panel.badge.as_deref().filter(|b| !b.is_empty());
            TabInfo {
                label: match badge {
                    Some(badge) => format!("{title} \u{b7} {badge}").into(),
                    None => title.clone().into(),
                },
                icon: panel.icon.as_deref().and_then(tone::icon),
                tooltip: Some(format!("A panel of {}", space.name()).into()),
                ..TabInfo::default()
            }
        }
        Body::Tool(tool) => TabInfo {
            label: tool.name().into(),
            dot_colour: (*tool == Tool::Console && space.errors > 0).then(theme::danger),
            tooltip: Some(format!("{} of {}", tool.name(), space.name()).into()),
            ..TabInfo::default()
        },
    }
}

/// Does this panel have a ×? A script says it for its own panels.
pub fn closable(app: &AppState, key: &str, cx: &App) -> bool {
    match app.spaces.docked.get(key).map(|d| &d.view.read(cx).body) {
        Some(Body::Script(panel)) => panel.closable,
        _ => true,
    }
}

/// The user looks at this panel now.
pub fn displayed(app: &mut AppState, key: &str, cx: &mut Context<AppState>) {
    let Some(docked) = app.spaces.docked.get(key).cloned() else {
        return;
    };
    let body = docked.view.read(cx).body.clone();
    match body {
        Body::Area => {
            let id = docked.space.read(cx).instance;
            if let Some(hub) = app.spaces.hub() {
                hub.update(cx, |hub, cx| {
                    if hub.active.replace(id) != Some(id) {
                        cx.notify();
                    }
                });
            }
        }
        Body::Tool(tool) => docked.space.update(cx, |space, cx| {
            space.dev.tool = tool;
            if tool == Tool::Inspector {
                let instance = space.instance;
                space.request(Request::Inspect { instance }, cx);
            }
        }),
        Body::Script(_) => {}
    }
}

/// The window closed a panel that this file did not close.
fn closed(app: &mut AppState, key: &str, cx: &mut Context<AppState>) {
    // A project that left the window took its panels along. Then no place has the panel any more.
    let by_user = app.ext_open_here(key, cx);
    let Some(d) = app.spaces.docked.remove(key) else {
        return;
    };
    let key = key.to_string();
    // The window is in the middle of its own change.
    cx.defer(move |cx| {
        let body = d.view.read(cx).body.clone();
        let _ = d.docks.update(cx, |docks, cx| {
            docks.held.retain(|held| held.key != key);
            if by_user {
                docks.shut(&d.space, body, cx);
            }
            docks.sync(cx);
        });
    });
}

/// The body of a panel of a script, or of a tool.
struct DockPanel {
    space: WeakEntity<SpaceView>,
    body: Body,
    _heard: Subscription,
}

impl Render for DockPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(space) = self.space.upgrade() else {
            return gone();
        };
        let ground = div().size_full().bg(theme::pane_bg());
        match &self.body {
            Body::Area => ground.child(space).into_any_element(),
            Body::Tool(tool) => {
                let tool = *tool;
                let body = space.update(cx, |space, cx| dev::tool(space, tool, window, cx));
                ground.child(body).into_any_element()
            }
            Body::Script(Panel { surface, flush, .. }) => {
                let meter = space.read(cx).meter.clone();
                ground
                    .child(placed(&space, &meter, surface, &Chain::docked(), !flush))
                    .into_any_element()
            }
        }
    }
}

/// A panel that this window has in its docks.
struct Held {
    key: String,
    /// The script has it in front of its stack.
    front: bool,
    /// What its tab said last.
    label: Label,
}

type Label = (SharedString, Option<Rgba>, Option<String>);

/// A panel that has a place in the mode on the screen.
struct Want {
    key: String,
    space: Entity<SpaceView>,
    body: Body,
    front: bool,
    /// [`kubiq_spaces::proto::DockedPanel::raise`], for a panel of `layout.dock`.
    raise: Option<u32>,
}

/// The panels of the spaces, held in step with the docks of one window.
pub struct Docks {
    /// Tells the panels of two windows apart.
    number: u64,
    app: WeakEntity<AppState>,
    hub: Entity<Hub>,
    held: Vec<Held>,
    watched: Vec<(InstanceId, Subscription)>,
    /// The last raise of each panel of `layout.dock`. A switch of the mode is no new one.
    raised: HashMap<(InstanceId, String), u32>,
}

impl Docks {
    pub fn new(app: &Entity<AppState>, hub: &Entity<Hub>, cx: &mut Context<Self>) -> Self {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        cx.observe(app, |this, _, cx| this.sync(cx)).detach();
        cx.observe(hub, |this, _, cx| this.sync(cx)).detach();
        Docks {
            number: NUMBER.fetch_add(1, Ordering::Relaxed),
            app: app.downgrade(),
            hub: hub.clone(),
            held: Vec::new(),
            watched: Vec::new(),
            raised: HashMap::new(),
        }
    }

    /// The user clicked the × of a panel.
    fn shut(&mut self, space: &Entity<SpaceView>, body: Body, cx: &mut Context<Self>) {
        match body {
            Body::Area => {
                let id = space.read(cx).instance;
                self.hub.update(cx, |hub, cx| hub.close(id, cx));
            }
            Body::Script(panel) => space.update(cx, |space, cx| {
                space.change_layout(LayoutChange::Close { panel: panel.id }, cx)
            }),
            Body::Tool(tool) => space.update(cx, |space, cx| {
                space.dev.hide(tool, space.source);
                cx.notify();
            }),
        }
    }

    /// The spaces that have a tab in the mode on the screen, with the side where each tab stands.
    fn areas(&self, app: &AppState, cx: &App) -> Vec<(Entity<SpaceView>, Pane)> {
        let hub = self.hub.read(cx);
        let open = hub.open.iter().map(|(_, view)| view.clone());
        let declared = |view: &Entity<SpaceView>| {
            let manifest = &view.read(cx).manifest;
            manifest.as_ref().map(|m| m.space.pane).unwrap_or_default()
        };
        let known = |view: &Entity<SpaceView>| {
            let view = view.read(cx);
            view.manifest.is_some() || matches!(view.phase, Phase::Crashed(_) | Phase::Closed)
        };
        match app.workbench.rail_mode {
            RailMode::SPACES => open
                .filter(known)
                .map(|view| {
                    let pane = declared(&view);
                    (view, pane)
                })
                .collect(),
            RailMode::IDE | RailMode::EXPLORER => {
                let front = hub.project();
                let registry = WindowRegistry::read(cx);
                let of_app = |view: &Entity<SpaceView>| view.read(cx).is_app();
                let here: Vec<_> = open
                    .filter(|view| {
                        let project = view.read(cx).project;
                        let owner = project.map(|id| registry.project_of(id));
                        of_app(view) || (owner.is_some() && owner == front)
                    })
                    .collect();
                // The one space of the project that is written here is what the user works on.
                let mut own = here.iter().filter(|view| !of_app(view));
                let alone = match (own.next(), own.next()) {
                    (Some(one), None) => app.writes_space(&one.read(cx).path, cx),
                    _ => false,
                };
                here.iter()
                    .filter(|view| known(view))
                    .cloned()
                    .map(|view| {
                        let pane = match alone && !of_app(&view) {
                            true => Pane::Centre,
                            false => declared(&view),
                        };
                        (view, pane)
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn wants(&self, app: &AppState, cx: &App) -> Vec<Want> {
        let areas = self.areas(app, cx);
        let active = self.hub.read(cx).active;
        let front = areas
            .iter()
            .find(|(view, _)| Some(view.read(cx).instance) == active)
            .or(areas.first())
            .cloned();
        let number = self.number;
        let docks = areas.iter().flat_map(|(space, _)| {
            let s = space.read(cx);
            opened(&s.layout).into_iter().map(|d| Want {
                key: format!(
                    "{}/{number}-{}/{}",
                    dock_spec(d.side).0,
                    s.instance,
                    d.panel.id
                ),
                space: space.clone(),
                body: Body::Script(d.panel),
                front: false,
                raise: Some(d.raise),
            })
        });
        let docks: Vec<Want> = docks.collect();
        let mut out: Vec<Want> = areas
            .into_iter()
            .map(|(space, pane)| Want {
                key: format!("{}/{number}-{}", pane_spec(pane).0, space.read(cx).instance),
                space,
                body: Body::Area,
                front: false,
                raise: None,
            })
            .chain(docks)
            .collect();
        let Some((space, pane)) = front else {
            return out;
        };
        let s = space.read(cx);
        // The IDE has panels of its own at its sides, and a companion is itself at a side.
        if app.workbench.rail_mode == RailMode::SPACES && pane.is_centre() {
            out.extend(
                scripts(&s.layout)
                    .into_iter()
                    .map(|(side, panel, front)| Want {
                        key: format!("{}/{number}-{}/{}", side.0, s.instance, panel.id),
                        space: space.clone(),
                        body: Body::Script(panel),
                        front,
                        raise: None,
                    }),
            );
        }
        let tools = TOOLS.iter();
        let tools = tools.filter(|tool| s.dev.shows(**tool) && tool.fits(s.source));
        out.extend(tools.map(|tool| Want {
            key: format!("{}/{}", SPACE_TOOL.0, tool.name()),
            space: space.clone(),
            body: Body::Tool(*tool),
            front: false,
            raise: None,
        }));
        out
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let open = self.hub.read(cx).open.clone();
        let runs = |id: InstanceId| open.iter().any(|(o, _)| *o == id);
        self.watched.retain(|(id, _)| runs(*id));
        // A panel that is gone can come again with the same number, because a reload counts anew.
        self.raised.retain(|(id, panel), _| {
            let space = open.iter().find(|(o, _)| o == id);
            space.is_some_and(|(_, view)| {
                let docks = &view.read(cx).layout.docks;
                docks.iter().any(|d| d.panel.id == *panel)
            })
        });
        for (id, view) in &open {
            if !self.watched.iter().any(|(w, _)| w == id) {
                let heard = cx.observe(view, |this, _, cx| this.sync(cx));
                self.watched.push((*id, heard));
            }
        }
        let wants = self.wants(app.read(cx), cx);

        // Out first, so that a panel that moved to another side can come in under its new key.
        let held = std::mem::take(&mut self.held);
        self.held = held
            .into_iter()
            .filter(|held| {
                let key = &held.key;
                let state = app.read(cx);
                let Some(docked) = state.spaces.docked.get(key) else {
                    return false;
                };
                let alive = runs(docked.space.read(cx).instance);
                let wanted = wants.iter().any(|w| w.key == *key);
                if wanted || (alive && !state.ext_open_here(key, cx)) {
                    return true;
                }
                app.update(cx, |app, cx| {
                    app.leave_ext_panel(key, cx);
                    let stays = alive && app.ext_open(key);
                    if !stays {
                        // First out of the table, so the answer is not read as a click on the ×.
                        app.spaces.docked.remove(key);
                        app.close_ext_panel(PanelKind::Extension(key.clone()), cx);
                    }
                    stays
                })
            })
            .collect();

        let raise = self.hub.read(cx).raise;
        let mut asked = None;
        for Want {
            key,
            space,
            body,
            front,
            raise: again,
        } in &wants
        {
            let docked = app.read(cx).spaces.docked.get(key).cloned();
            let same = docked.filter(|d| d.space == *space);
            match same {
                Some(docked) => {
                    if docked.view.read(cx).body != *body {
                        docked.view.update(cx, |view, cx| {
                            view.body = body.clone();
                            cx.notify();
                        });
                    }
                }
                None => {
                    let view = cx.new(|cx| DockPanel {
                        space: space.downgrade(),
                        body: body.clone(),
                        _heard: cx.observe(space, |_, _, cx| cx.notify()),
                    });
                    let docked = Docked {
                        docks: cx.weak_entity(),
                        space: space.clone(),
                        view,
                    };
                    app.update(cx, |app, cx| {
                        app.spaces.docked.insert(key.clone(), docked);
                        cx.notify();
                    });
                }
            }
            let known = self.held.iter_mut().find(|held| held.key == *key);
            let comes = *front && !known.as_ref().is_some_and(|held| held.front);
            match known {
                Some(held) => held.front = *front,
                None => self.held.push(Held {
                    key: key.clone(),
                    front: *front,
                    label: Label::default(),
                }),
            }
            let id = space.read(cx).instance;
            let again = match (again, body) {
                (Some(n), Body::Script(panel)) => {
                    self.raised.insert((id, panel.id.clone()), *n) != Some(*n)
                }
                _ => false,
            };
            let here = app.read(cx).ext_open_here(key, cx);
            let reveal = match body {
                Body::Area => raise == Some(id),
                Body::Script(_) => comes || again,
                // The bottom dock of a mode can be closed when the tools come to it.
                Body::Tool(tool) => {
                    let dev = &space.read(cx).dev;
                    dev.asked == Some(*tool) || (!here && dev.tool == *tool)
                }
            };
            if reveal && matches!(body, Body::Tool(_)) {
                asked = Some((space.clone(), key.clone()));
            } else if reveal {
                app.update(cx, |app, cx| app.open_ext_panel(key.clone(), cx));
            } else if !here {
                app.update(cx, |app, cx| app.add_ext_panel(key.clone(), cx));
            }
        }
        // The tools stand in one row, so the one that the user asked for comes last.
        if let Some((space, key)) = asked {
            space.update(cx, |space, _| space.dev.asked = None);
            app.update(cx, |app, cx| app.open_ext_panel(key, cx));
        }
        // A space that says no manifest yet has no side to stand on, so its raise waits.
        let shown = |id| {
            let known = open.iter().find(|(o, _)| *o == id);
            known.is_none_or(|(_, view)| {
                view.read(cx).manifest.is_some()
                    || wants
                        .iter()
                        .any(|w| w.space == *view && w.body == Body::Area)
            })
        };
        if raise.is_some_and(shown) {
            self.hub.update(cx, |hub, _| hub.raise = None);
        }
        self.tell(&open, &wants, cx);
        self.relabel(&app, cx);
    }

    /// Tell the spaces which of their panels stand in the docks now.
    fn tell(
        &self,
        open: &[(InstanceId, Entity<SpaceView>)],
        wants: &[Want],
        cx: &mut Context<Self>,
    ) {
        for (_, space) in open {
            let docked = wants
                .iter()
                .filter(|w| w.space == *space)
                .filter_map(|w| match &w.body {
                    Body::Script(panel) => Some(panel.id.clone()),
                    _ => None,
                })
                .collect();
            if space.read(cx).docked != docked {
                space.update(cx, |space, cx| {
                    space.docked = docked;
                    cx.notify();
                });
            }
        }
    }

    /// The window draws its tabs again when one of them says something else.
    fn relabel(&mut self, app: &Entity<AppState>, cx: &mut Context<Self>) {
        let mut changed = false;
        for held in &mut self.held {
            let state = app.read(cx);
            let info = tab(state, &held.key, cx);
            let icon = state.spaces.docked.get(&held.key);
            let icon = icon.and_then(|d| d.space.read(cx).icon_name());
            let label = (info.label, info.dot_colour, icon);
            changed |= std::mem::replace(&mut held.label, label.clone()) != label;
        }
        if changed {
            app.update(cx, |_, cx| cx.notify());
        }
    }
}

/// The panels of `layout.dock`. A region that holds a panel of the same id goes first, because two
/// panels of one id would be one panel of the window.
fn opened(layout: &Layout) -> Vec<DockedPanel> {
    let regions = [&layout.left, &layout.centre, &layout.right, &layout.bottom];
    let inside: Vec<&str> = (regions.into_iter().flatten())
        .flat_map(|r| r.all_panels())
        .map(|p| p.id.as_str())
        .collect();
    let mut out: Vec<DockedPanel> = Vec::new();
    for one in &layout.docks {
        let id = one.panel.id.as_str();
        if !inside.contains(&id) && out.iter().all(|d| d.panel.id != id) {
            out.push(one.clone());
        }
    }
    out
}

/// The panels of a script that stand in the docks: the side, the panel, and whether it is in front.
fn scripts(layout: &Layout) -> Vec<(SlotId, Panel, bool)> {
    let sides: [(SlotId, &Option<Region>); 4] = [
        (SPACE_LEFT, &layout.left),
        (SPACE_CENTRE, &layout.centre),
        (SPACE_RIGHT, &layout.right),
        (SPACE_BOTTOM, &layout.bottom),
    ];
    // The tab of a space with nothing in it would say nothing.
    let centre = layout.centre.as_ref().is_some_and(|r| !r.is_empty());
    let mut out: Vec<(SlotId, Panel, bool)> = Vec::new();
    for (side, region) in sides {
        let usual = side != SPACE_CENTRE && centre;
        for (_, stack) in region.iter().flat_map(|r| r.stacks("")) {
            let front = stack
                .active
                .as_ref()
                .or(stack.panels.first().map(|p| &p.id));
            for panel in stack.panels.iter().filter(|p| p.dock.unwrap_or(usual)) {
                // Two panels of one id would be one panel of the window.
                if out.len() < MOST && out.iter().all(|(_, p, _)| p.id != panel.id) {
                    out.push((side, panel.clone(), front == Some(&panel.id)));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(ids: &[(&str, Option<bool>)]) -> Option<Region> {
        let panel = |(id, dock): &(&str, Option<bool>)| Panel {
            id: id.to_string(),
            title: id.to_string(),
            surface: id.to_string(),
            dock: *dock,
            ..Panel::default()
        };
        Some(Region {
            panels: ids.iter().map(panel).collect(),
            ..Region::default()
        })
    }

    fn taken(layout: &Layout) -> Vec<(&'static str, String, bool)> {
        let all = scripts(layout).into_iter();
        all.map(|(side, panel, front)| (side.0, panel.id, front))
            .collect()
    }

    #[test]
    fn the_side_panels_stand_in_the_docks_until_the_script_says_no() {
        let (yes, no) = (Some(true), Some(false));
        let layout = Layout {
            left: region(&[("a", None), ("b", no), ("c", yes)]),
            centre: region(&[("d", None), ("e", yes)]),
            right: region(&[("a", yes), ("f", None)]),
            bottom: region(&[("g", None)]),
            ..Layout::default()
        };
        let expected = [
            (SPACE_LEFT.0, "a", true),
            (SPACE_LEFT.0, "c", false),
            (SPACE_CENTRE.0, "e", false),
            (SPACE_RIGHT.0, "f", false),
            (SPACE_BOTTOM.0, "g", true),
        ];
        let expected: Vec<_> = expected.map(|(s, id, f)| (s, id.to_string(), f)).into();
        assert_eq!(taken(&layout), expected);
    }

    #[test]
    fn a_space_with_no_centre_keeps_its_panels() {
        let layout = Layout {
            left: region(&[("a", None), ("b", Some(true))]),
            ..Layout::default()
        };
        assert_eq!(taken(&layout), [(SPACE_LEFT.0, "b".to_string(), false)]);
    }

    #[test]
    fn a_panel_of_an_id_stands_in_one_place() {
        let dock = |side, id: &str| DockedPanel {
            side,
            panel: Panel {
                id: id.into(),
                ..Panel::default()
            },
            raise: 1,
        };
        let layout = Layout {
            left: region(&[("a", None)]),
            docks: vec![
                dock(Pane::Right, "a"),
                dock(Pane::Right, "b"),
                dock(Pane::Bottom, "b"),
            ],
            ..Layout::default()
        };
        assert_eq!(opened(&layout), [dock(Pane::Right, "b")]);
    }

    #[test]
    fn the_docks_take_only_so_many_panels() {
        let ids: Vec<String> = (0..12).map(|i| i.to_string()).collect();
        let ids: Vec<_> = ids.iter().map(|id| (id.as_str(), Some(true))).collect();
        let layout = Layout {
            right: region(&ids),
            ..Layout::default()
        };
        assert_eq!(taken(&layout).len(), MOST);
    }
}
