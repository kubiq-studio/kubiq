//! Where the parts of a space stand in the window, as the frame that draws them says. A picture of a
//! space (`app::space_picture`) holds only what stands here.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{Bounds, Pixels, Window};
use kubiq_spaces::proto::Panel;

use crate::ui::spaces::canvas::CanvasState;
use crate::ui::spaces::surface::DEPTH;
use crate::ui::spaces::view::SpaceView;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Spot {
    /// The tab of the space, without the panels that stand in other docks.
    Space,
    Surface(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The part that is in view, in the logical pixels of the window.
    pub bounds: Bounds<Pixels>,
    /// A part of it is out of view.
    pub cut: bool,
}

impl Place {
    fn size(&self) -> f32 {
        f32::from(self.bounds.size.width) * f32::from(self.bounds.size.height)
    }
}

/// It is shared with the elements, because a draw must not change the view.
#[derive(Clone, Default)]
pub struct Places(Rc<RefCell<BTreeMap<Spot, Place>>>);

impl Places {
    /// Forget every place, so that the next frame says what it draws.
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub fn forget(&self, surface: &str) {
        let mut all = self.0.borrow_mut();
        all.remove(&Spot::Surface(surface.into()));
    }

    /// An element says its own place while it is laid out. Of a surface that stands in two places,
    /// the larger one stays.
    pub fn stands(&self, spot: Spot, bounds: Bounds<Pixels>, window: &Window) {
        let seen = bounds.intersect(&window.content_mask().bounds);
        let place = Place {
            bounds: seen,
            cut: seen != bounds,
        };
        if place.bounds.is_empty() {
            return;
        }
        let mut all = self.0.borrow_mut();
        let held = all.entry(spot).or_insert(place);
        if place.size() > held.size() {
            *held = place;
        }
    }

    pub fn space(&self) -> Option<Place> {
        self.0.borrow().get(&Spot::Space).copied()
    }

    pub fn surface(&self, id: &str) -> Option<Place> {
        let all = self.0.borrow();
        all.get(&Spot::Surface(id.into())).copied()
    }
}

/// What a name of a view stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub surface: String,
    /// The panel that shows it. `None` for a surface that no panel leads to.
    pub panel: Option<String>,
}

impl SpaceView {
    fn every_panel(&self) -> Vec<&Panel> {
        let l = &self.layout;
        let regions = [&l.left, &l.centre, &l.right, &l.bottom];
        let regions = regions.into_iter().flatten();
        regions.flat_map(|r| r.all_panels()).collect()
    }

    fn has_surface(&self, id: &str) -> bool {
        self.forms.contains_key(id)
            || self.canvases.contains_key(id)
            || self.pages.contains_key(id)
            || self.views.contains_key(id)
    }

    /// The panel or the surface with this id. The error names the ones that there are.
    pub fn named(&self, id: &str) -> Result<Named, String> {
        if let Some(panel) = self.every_panel().into_iter().find(|p| p.id == id) {
            return Ok(Named {
                surface: panel.surface.clone(),
                panel: Some(panel.id.clone()),
            });
        }
        if self.has_surface(id) {
            return Ok(Named {
                surface: id.into(),
                panel: self.leads_to(id, DEPTH),
            });
        }
        let list = |mut ids: Vec<&String>| {
            ids.sort();
            ids.dedup();
            match ids.is_empty() {
                true => "none".to_string(),
                false => ids.into_iter().cloned().collect::<Vec<_>>().join(", "),
            }
        };
        let panels = self.every_panel().into_iter().map(|p| &p.id).collect();
        let forms = self.forms.keys();
        let surfaces = forms
            .chain(self.canvases.keys())
            .chain(self.pages.keys())
            .chain(self.views.keys());
        Err(format!(
            "The space has no view `{id}`. Its panels: {}. Its surfaces: {}.",
            list(panels),
            list(surfaces.collect())
        ))
    }

    /// The panel that shows a surface, itself or on a canvas.
    fn leads_to(&self, surface: &str, depth: usize) -> Option<String> {
        let mut panels = self.every_panel().into_iter();
        if let Some(panel) = panels.find(|p| p.surface == surface) {
            return Some(panel.id.clone());
        }
        let holds = |canvas: &CanvasState| {
            let mut nodes = canvas.doc.nodes.iter();
            nodes.any(|n| n.surface.as_deref() == Some(surface))
        };
        let mut boards: Vec<_> = self.canvases.iter().filter(|(_, c)| holds(c)).collect();
        boards.sort_by_key(|(id, _)| *id);
        let up = |(id, _): (&String, _)| self.leads_to(id, depth - 1);
        boards.into_iter().filter(|_| depth > 0).find_map(up)
    }

    /// Is this panel the one in front of its stack?
    pub fn in_front(&self, panel: &str) -> bool {
        let l = &self.layout;
        let regions = [&l.left, &l.centre, &l.right, &l.bottom];
        let stacks = regions.into_iter().flatten().flat_map(|r| r.stacks(""));
        stacks.into_iter().any(|(_, stack)| {
            let first = stack.panels.first().map(|p| &p.id);
            stack.active.as_ref().or(first).is_some_and(|a| a == panel)
        })
    }

    /// The panels that the last frame did not draw.
    pub fn behind(&self) -> Vec<String> {
        let places = &self.meter.places;
        let panels = self.every_panel().into_iter();
        let hidden = panels.filter(|p| places.surface(&p.surface).is_none());
        hidden.map(|p| p.id.clone()).collect()
    }
}
