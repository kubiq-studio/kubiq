//! The panels of a space that stand in the docks of the Kubiq window, beside Kubiq's own panels.
//!
//! A panel of a script with `dock: true` becomes an extension panel of the window. The space in front
//! has its panels there, and no other space. With no project open the window has no place for an
//! extension panel, so the panel stays in its region of the space.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::app::AppState;
use crate::ext::ids::{SPACE_BOTTOM, SPACE_CENTRE, SPACE_LEFT, SPACE_RIGHT};
use crate::ext::panel::{ExtPanelSpec, register as add_panel};
use crate::ext::{Registry, SlotId};
use crate::state::{PanelKind, RailMode, Region as Side};
use crate::theme;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EntityId, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, WeakEntity, Window, div,
};
use gpui_component::IconName;
use kubiq_proto::ids::ProjectId;
use kubiq_spaces::proto::{Layout, LayoutChange, Panel, Region};

use crate::ui::spaces::hub::Hub;
use crate::ui::spaces::surface::{Chain, note, placed};
use crate::ui::spaces::view::SpaceView;

/// The panels of one space in the docks. The rest stands in the space.
const MOST: usize = 4;

/// One panel in a dock. The window has them by key in `SpacesState`, because an extension panel is
/// drawn by a plain function that knows only its key.
#[derive(Clone)]
pub struct Docked {
    docks: WeakEntity<Docks>,
    view: Entity<DockPanel>,
}

pub fn panel(reg: &mut Registry<ExtPanelSpec>) {
    for (id, home) in [
        (SPACE_LEFT, Side::Left),
        (SPACE_RIGHT, Side::Right),
        (SPACE_BOTTOM, Side::Bottom),
        (SPACE_CENTRE, Side::Centre),
    ] {
        add_panel(
            reg,
            ExtPanelSpec {
                id,
                title: |app, key, cx| match app.spaces.docked.get(key) {
                    Some(d) => d.view.read(cx).title(cx),
                    None => "Space".into(),
                },
                render: |app, key, _, _| match app.spaces.docked.get(key) {
                    Some(d) => div().size_full().child(d.view.clone()).into_any_element(),
                    None => gone(),
                },
                closed: Some(closed),
                home,
            },
        );
    }
}

fn gone() -> AnyElement {
    note("The space of this panel is closed.", IconName::Frame)
}

/// The window closed a panel that this file did not close.
fn closed(app: &mut AppState, key: &str, cx: &mut Context<AppState>) {
    let Some(d) = app.spaces.docked.remove(key) else {
        return;
    };
    let project = app.project(cx);
    let key = key.to_string();
    // The window is in the middle of its own change.
    cx.defer(move |cx| {
        let _ = d
            .docks
            .update(cx, |docks, cx| docks.closed(&key, project, cx));
    });
}

/// The body of one panel in a dock.
struct DockPanel {
    space: WeakEntity<SpaceView>,
    panel: Panel,
}

impl DockPanel {
    fn title(&self, _: &App) -> SharedString {
        self.panel.title.clone().into()
    }
}

impl Render for DockPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(space) = self.space.upgrade() else {
            return gone();
        };
        let meter = space.read(cx).meter.clone();
        let Panel { surface, flush, .. } = &self.panel;
        div()
            .size_full()
            .bg(theme::pane_bg())
            .child(placed(&space, &meter, surface, &Chain::docked(), !flush))
            .into_any_element()
    }
}

/// A panel that this window has in its docks.
struct Held {
    key: String,
    project: ProjectId,
    space: Entity<SpaceView>,
    view: Entity<DockPanel>,
    id: String,
    /// The script has it in front of its stack.
    front: bool,
    /// The rail mode that it was last opened in. A panel is open in a mode, and not in a window.
    mode: RailMode,
}

/// The panels of the space in front, held in step with the docks of one window.
pub struct Docks {
    /// Tells the panels of two windows apart.
    number: u64,
    app: WeakEntity<AppState>,
    hub: Entity<Hub>,
    held: Vec<Held>,
    watched: Option<(EntityId, Subscription)>,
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
            watched: None,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let front = self.hub.read(cx).front().cloned();
        if self.watched.as_ref().map(|(id, _)| *id) != front.as_ref().map(Entity::entity_id) {
            self.watched = front.as_ref().map(|space| {
                (
                    space.entity_id(),
                    cx.observe(space, |this, _, cx| this.sync(cx)),
                )
            });
        }
        let (project, mode) = {
            let app = app.read(cx);
            (app.project(cx), app.workbench.rail_mode)
        };
        let here = mode == RailMode::SPACES || mode == RailMode::SPACE_IDE;
        let wanted = match (&front, project) {
            (Some(space), Some(_)) => wanted(&space.read(cx).layout),
            _ => Vec::new(),
        };

        // Out first, so that a panel that moved to another side can come in under its new key.
        let number = self.number;
        let stays = |held: &Held| {
            Some(held.project) == project
                && Some(&held.space) == front.as_ref()
                && wanted
                    .iter()
                    .any(|w| key_of(number, &held.space, w, cx) == held.key)
        };
        let (kept, out): (Vec<Held>, Vec<Held>) =
            std::mem::take(&mut self.held).into_iter().partition(stays);
        self.held = kept;
        for held in &out {
            let kind = PanelKind::Extension(held.key.clone());
            app.update(cx, |app, cx| {
                // First out of the table, so the answer is not read as a click on the ×.
                app.spaces.docked.remove(&held.key);
                app.close_ext_panel(kind, cx);
            });
        }

        let mut retitled = false;
        for w in wanted {
            let (Some(space), Some(project)) = (&front, project) else {
                break;
            };
            let key = key_of(number, space, &w, cx);
            let show = match self.held.iter_mut().find(|h| h.key == key) {
                Some(held) => {
                    retitled |= held.view.read(cx).panel.title != w.panel.title;
                    let moved = here && std::mem::replace(&mut held.mode, mode) != mode;
                    let comes = moved || (w.front && !held.front);
                    held.front = w.front;
                    held.view.update(cx, |view, cx| {
                        view.panel = w.panel;
                        cx.notify();
                    });
                    comes
                }
                // A panel opens only in the mode on the screen.
                None if !here => continue,
                None => {
                    let weak = space.downgrade();
                    let id = w.panel.id.clone();
                    let view = cx.new(|_| DockPanel {
                        space: weak,
                        panel: w.panel,
                    });
                    let docked = Docked {
                        docks: cx.weak_entity(),
                        view: view.clone(),
                    };
                    app.update(cx, |app, _| app.spaces.docked.insert(key.clone(), docked));
                    self.held.push(Held {
                        key: key.clone(),
                        project,
                        space: space.clone(),
                        view,
                        id,
                        front: w.front,
                        mode,
                    });
                    true
                }
            };
            if show && here {
                app.update(cx, |app, cx| app.open_ext_panel(key, cx));
            }
        }
        if retitled {
            app.update(cx, |_, cx| cx.notify());
        }
        self.tell(out.iter().map(|h| h.space.clone()).chain(front), cx);
    }

    /// Tell the spaces which of their panels stand here.
    fn tell(&self, spaces: impl Iterator<Item = Entity<SpaceView>>, cx: &mut Context<Self>) {
        for space in spaces {
            let here = self.held.iter().filter(|h| h.space == space);
            let docked = here.map(|h| h.id.clone()).collect();
            if space.read(cx).docked != docked {
                space.update(cx, |space, cx| {
                    space.docked = docked;
                    cx.notify();
                });
            }
        }
    }

    fn closed(&mut self, key: &str, project: Option<ProjectId>, cx: &mut Context<Self>) {
        let Some(at) = self.held.iter().position(|h| h.key == key) else {
            return;
        };
        let held = self.held.remove(at);
        // The project left the window with its panels. The script keeps its panel, and the next
        // project gets it.
        if Some(held.project) == project {
            let change = LayoutChange::Close { panel: held.id };
            held.space
                .update(cx, |space, cx| space.change_layout(change, cx));
        }
        self.tell([held.space].into_iter(), cx);
        self.sync(cx);
    }
}

/// `<id of the spec>/<window>-<space>/<panel>`
fn key_of(number: u64, space: &Entity<SpaceView>, wanted: &Wanted, cx: &App) -> String {
    let instance = space.read(cx).instance;
    let (side, id) = (wanted.side.0, &wanted.panel.id);
    format!("{side}/{number}-{instance}/{id}")
}

/// A panel that a script wants in a dock.
struct Wanted {
    side: SlotId,
    panel: Panel,
    front: bool,
}

fn wanted(layout: &Layout) -> Vec<Wanted> {
    let sides: [(SlotId, &Option<Region>); 4] = [
        (SPACE_LEFT, &layout.left),
        (SPACE_CENTRE, &layout.centre),
        (SPACE_RIGHT, &layout.right),
        (SPACE_BOTTOM, &layout.bottom),
    ];
    let mut out: Vec<Wanted> = Vec::new();
    for (side, region) in sides {
        for (_, stack) in region.iter().flat_map(|r| r.stacks("")) {
            for panel in stack.panels.iter().filter(|p| p.dock) {
                // Two panels of one id would be one panel of the window.
                if out.len() < MOST && out.iter().all(|w| w.panel.id != panel.id) {
                    out.push(Wanted {
                        side,
                        panel: panel.clone(),
                        front: stack.active.as_ref() == Some(&panel.id),
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(id: &str, dock: bool) -> Panel {
        Panel {
            id: id.into(),
            title: id.into(),
            icon: None,
            badge: None,
            surface: id.into(),
            closable: false,
            flush: false,
            dock,
        }
    }

    #[test]
    fn the_docks_take_the_first_panels_that_ask_for_it() {
        let region = |ids: &[(&str, bool)]| {
            Some(Region {
                panels: ids.iter().map(|(id, dock)| panel(id, *dock)).collect(),
                active: ids.first().map(|(id, _)| id.to_string()),
                ..Region::default()
            })
        };
        let layout = Layout {
            left: region(&[("a", true), ("b", false), ("c", true)]),
            centre: region(&[("d", false)]),
            right: region(&[("a", true), ("e", true)]),
            bottom: region(&[("f", true), ("g", true)]),
        };
        let taken: Vec<_> = wanted(&layout)
            .into_iter()
            .map(|w| (w.side.0, w.panel.id, w.front))
            .collect();
        let expected = [
            (SPACE_LEFT.0, "a", true),
            (SPACE_LEFT.0, "c", false),
            (SPACE_RIGHT.0, "e", false),
            (SPACE_BOTTOM.0, "f", true),
        ];
        let expected: Vec<_> = expected.map(|(s, id, f)| (s, id.to_string(), f)).into();
        assert_eq!(taken, expected);
    }
}
