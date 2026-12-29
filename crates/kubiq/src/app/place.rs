//! Coming back to a **place**: a project root in one rail mode.
//!
//! When the user leaves a place, the window notes the tab each dock group displays and the panel
//! that has the keyboard. When the user comes back, both are put back. The saved layout cannot do
//! this alone. The lenses share one arrangement, and a tab that one lens hides loses its turn when
//! the user picks another tab in a second lens. A saved layout also says nothing about the keyboard.
//!
//! The memory is for this process only. Across a restart the saved layout gives the displayed tab.

use std::collections::HashSet;

use gpui::WeakFocusHandle;

use super::*;

/// A root on screen, in the rail mode it is on screen in.
pub(super) type Place = (ProjectId, RailMode);

/// How the user left one place.
#[derive(Clone, Default)]
pub(super) struct PlaceMemory {
    /// The tab each dock group displayed.
    shown: Vec<PanelKind>,
    /// The panel that had the keyboard, and the element in it that held the focus.
    focus: Option<(PanelKind, WeakFocusHandle)>,
}

/// What a frame knows about the place it draws, when that place is not the last frame's.
pub(super) struct Arrival {
    place: Place,
    memory: PlaceMemory,
    /// What the gesture that moved the window also opened. It wins over the memory.
    explicit: Vec<PanelKind>,
    /// The gesture asked for the keyboard.
    keyboard_asked: bool,
}

impl AppState {
    /// Whether the user can see a panel of this kind now: in the tree, in front of its group, and
    /// in a region that is open.
    pub fn kind_on_screen(&self, kind: &PanelKind, cx: &App) -> bool {
        self.panels
            .get(kind)
            .is_some_and(|panel| dock::on_screen(&self.dock, panel, cx))
    }

    /// Whether a panel of this kind is the tab that its group displays. The region can be closed.
    pub(crate) fn kind_displayed(&self, kind: &PanelKind, cx: &App) -> bool {
        let id = self.panels.get(kind).map(|p| PanelId::from(p.entity_id()));
        id.is_some_and(|id| dock::displayed(&self.dock, cx).contains(&id))
    }

    /// The place on screen.
    pub(super) fn place(&self, cx: &App) -> Option<Place> {
        self.project(cx).map(|id| (id, self.workbench.rail_mode))
    }

    /// The window has moved to another place, and the move has queued its own panel edits.
    /// `place_mark` separates them from the edits the gesture queues after it.
    pub(super) fn note_move(&mut self) {
        self.place_mark = self.pending_panels.len();
    }

    /// Whether the window knows which panel had the keyboard in `place`.
    pub(super) fn remembers_focus(&self, place: Place) -> bool {
        self.places
            .get(&place)
            .is_some_and(|memory| memory.focus.is_some())
    }

    /// Forget every place of a root: it closed, moved away, or its furniture came from the host.
    pub(super) fn forget_places(&mut self, root: ProjectId) {
        self.places.retain(|(id, _), _| *id != root);
        self.hidden_regions.retain(|(id, _, _)| *id != root);
        if self.drawn_place.is_some_and(|(id, _)| id == root) {
            self.drawn_place = None;
        }
    }

    /// Runs first in every frame, while the dock and the focus are still those of the last frame.
    /// Notes the panel with the keyboard, and the displayed tabs when the window has moved.
    /// Answers with the memory of the new place, if the window has one.
    ///
    /// A focus outside every panel (the rail icon the user just clicked, a dialog's field) changes
    /// nothing: the panel that had the keyboard before it is the one to come back to.
    pub(super) fn settle_place(&mut self, window: &Window, cx: &App) -> Option<Arrival> {
        let now = self.place(cx);
        let moved = now != self.drawn_place;
        if let Some(place) = self.drawn_place {
            let focus = window.focused(cx).and_then(|focused| {
                self.panels
                    .iter()
                    .find(|(_, panel)| {
                        gpui::Focusable::focus_handle(panel.read(cx), cx).contains(&focused, window)
                    })
                    .map(|(kind, _)| (kind.clone(), focused.downgrade()))
            });
            if focus.is_some() || moved {
                let shown = moved.then(|| self.shown_tabs(cx));
                let memory = self.places.entry(place).or_default();
                memory.focus = focus.or(memory.focus.take());
                if let Some(shown) = shown {
                    memory.shown = shown;
                }
            }
        }
        if !moved {
            return None;
        }
        self.drawn_place = now;
        let place = now?;
        let memory = self.places.get(&place)?.clone();
        let explicit = self
            .pending_panels
            .iter()
            .skip(self.place_mark)
            .filter_map(|edit| match edit {
                PanelEdit::Open(kind) | PanelEdit::Reveal(kind) => Some(kind.clone()),
                PanelEdit::Close(_) => None,
            })
            .filter(|kind| self.belongs_here(kind, cx))
            .collect();
        Some(Arrival {
            place,
            memory,
            explicit,
            keyboard_asked: self.pending_focus.is_some() || self.pending_editor_focus.is_some(),
        })
    }

    /// The tab each group draws. A group whose selected tab is hidden draws its first visible one.
    fn shown_tabs(&self, cx: &App) -> Vec<PanelKind> {
        let by_id: HashMap<PanelId, (&PanelKind, bool)> = self
            .panels
            .iter()
            .map(|(kind, panel)| {
                (
                    PanelId::from(panel.entity_id()),
                    (kind, panel.read(cx).is_visible()),
                )
            })
            .collect();
        let selected = dock::displayed(&self.dock, cx);
        dock::groups(&self.dock, cx)
            .into_iter()
            .filter_map(|(_, _, panels)| {
                let drawn = |id: &&PanelId| by_id.get(*id).is_some_and(|(_, visible)| *visible);
                let shown = panels
                    .iter()
                    .filter(drawn)
                    .find(|id| selected.contains(id))
                    .or_else(|| panels.iter().find(drawn))?;
                by_id.get(shown).map(|(kind, _)| (*kind).clone())
            })
            .collect()
    }

    /// Put a place back as the user left it, after the dock holds that place's panels. `revealed`
    /// is what this frame's panel edits brought forward: its groups keep it.
    ///
    /// Only the selection moves. A region the user closed stays closed. The one region that opens
    /// is one the window put away itself, because the last place hides every panel in it. The
    /// saved layout does not change: all of this is the window's own (`Self::note_settled`),
    /// unless the user's arrangement was already waiting to be written.
    pub(super) fn return_to_place(
        &mut self,
        arrival: Option<Arrival>,
        revealed: Vec<PanelKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(arrival) = arrival else {
            return;
        };
        let written = self.is_settled_echo(cx) || self.is_written_down(arrival.place, cx);
        let id_of = |this: &Self, kind: &PanelKind| {
            this.panels
                .get(kind)
                .map(|panel| PanelId::from(panel.entity_id()))
        };
        let asked: HashSet<PanelId> = revealed
            .iter()
            .chain(&arrival.explicit)
            .filter_map(|kind| id_of(self, kind))
            .collect();
        let selected = dock::displayed(&self.dock, cx);
        let groups = dock::groups(&self.dock, cx);
        for kind in &arrival.memory.shown {
            let Some(id) = id_of(self, kind) else {
                continue;
            };
            let region = groups
                .iter()
                .find(|(_, _, panels)| panels.contains(&id))
                .map(|(region, _, _)| *region);
            let free = groups
                .iter()
                .find(|(_, _, panels)| panels.contains(&id))
                .is_some_and(|(_, _, panels)| !panels.iter().any(|held| asked.contains(held)));
            let drawn = self
                .panels
                .get(kind)
                .is_some_and(|panel| panel.read(cx).is_visible());
            let slot = (arrival.place.0, arrival.place.1.layout_slot());
            if drawn
                && let Some(region) = region
                && self.hidden_regions.remove(&(slot.0, slot.1, region))
            {
                let placement = dock::placement_of(region);
                self.dock.update(cx, |dock, cx| {
                    if !dock.is_dock_open(placement) {
                        dock.toggle_dock(placement, window, cx);
                    }
                });
            }
            if free && drawn && !selected.contains(&id) {
                self.dock
                    .update(cx, |dock, cx| dock.select_panel(id, window, cx));
            }
        }
        if written {
            self.note_settled(cx);
        }

        if arrival.keyboard_asked || !arrival.explicit.is_empty() {
            return;
        }
        let Some((kind, handle)) = arrival.memory.focus else {
            return;
        };
        let place = arrival.place;
        // After this frame, and after the dock has told each panel which one its group displays:
        // the dock queued those notices above, on the same queue. Each one asks for the keyboard
        // for its own panel, so an answer given now would be lost to whichever came last.
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let _ = this.update_in(cx, |this, window, cx| {
                this.give_keyboard_back(place, kind, handle, window, cx);
            });
        })
        .detach();
    }

    /// The last step of [`Self::return_to_place`]: the keyboard goes back to the panel that had it.
    fn give_keyboard_back(
        &mut self,
        place: Place,
        kind: PanelKind,
        handle: WeakFocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asked_since = self
            .pending_panels
            .iter()
            .any(|edit| matches!(edit, PanelEdit::Reveal(_)));
        if self.drawn_place != Some(place) || asked_since {
            return;
        }
        // A dialog or a menu that is up keeps the keyboard.
        if self.top_layer().is_some() || crate::ui::shell::overlaid(self, cx) {
            self.pending_focus = None;
            self.pending_editor_focus = None;
            return;
        }
        // Closed, behind another tab, or in a region that is put away: the dock's choice stands.
        if !self.kind_on_screen(&kind, cx) {
            return;
        }
        let Some(panel) = self.panels.get(&kind).cloned() else {
            return;
        };
        self.blur_panes(cx);
        self.panel_displayed(kind.clone(), cx);
        let own = gpui::Focusable::focus_handle(panel.read(cx), cx);
        match handle
            .upgrade()
            .filter(|handle| own.contains(handle, window))
        {
            Some(handle) => {
                self.pending_editor_focus = None;
                handle.focus(window, cx);
                if let Some(key) = kind.browser_key() {
                    crate::ui::web_view::focus_page(key, &handle, cx);
                }
            }
            // The element is gone or not drawn yet. An editor still waits for its buffer
            // (`pending_editor_focus`). Every other panel takes the keyboard itself.
            None if self.pending_editor_focus.is_some() => {}
            None => own.focus(window, cx),
        }
        cx.notify();
    }
}
