//! What the interface spends on each surface of a space.
//!
//! The view of a space holds one [`Meter`], and [`crate::ui::spaces::view::SpaceView::draw_stats`] reads it. A
//! draw costs four reads of the clock.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use serde::Serialize;

use crate::ui::spaces::element::Heard;
use crate::ui::spaces::places::Places;

/// One surface. A time is in microseconds. `longest` is over the time since the last report.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceStats {
    /// `a2ui`, `canvas` or `html`.
    pub kind: &'static str,
    pub size: SurfaceSize,
    /// The cap that the surface passes, in the words that stand in its place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over: Option<String>,
    /// The batches of changes that it took, since the last report.
    pub changes: u64,
    /// How often it was drawn, since the last report. Two panels of one surface are two draws.
    pub draws: u64,
    pub apply: Spent,
    /// To build the elements, to lay them out and to place them. GPUI does the three in one pass over
    /// the tree, so they are one number. A surface inside this one is not in it.
    pub layout: Spent,
    /// To paint into the scene. The time of the graphics card is not in it.
    pub paint: Spent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Spent {
    pub last_us: u64,
    pub longest_us: u64,
}

/// What a surface holds. A field that its kind does not have is 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceSize {
    pub nodes: usize,
    pub edges: usize,
    pub groups: usize,
    /// The components that are drawn, with those of a template for each of its items.
    pub components: usize,
    /// What the components cost to lay out, against as many in a flat list.
    pub layout: usize,
    /// Components inside each other.
    pub depth: usize,
    /// The rows of tables, the items of trees and the lines of logs.
    pub rows: usize,
    /// The values of charts.
    pub points: usize,
}

impl Spent {
    fn add(&mut self, took: Duration) {
        self.last_us = took.as_micros() as u64;
        self.longest_us = self.longest_us.max(self.last_us);
    }
}

impl SurfaceStats {
    pub fn applied(&mut self, took: Duration) {
        self.changes += 1;
        self.apply.add(took);
    }
}

impl Heard for SurfaceStats {
    fn laid_out(&mut self, took: Duration) {
        self.draws += 1;
        self.layout.add(took);
    }

    fn painted(&mut self, took: Duration) {
        self.paint.add(took);
    }
}

/// The surfaces of one space by their ids. It is shared with the elements, because a draw must not
/// change the view: that would ask for the next draw.
#[derive(Default)]
pub struct Meter {
    surfaces: RefCell<BTreeMap<String, Rc<RefCell<SurfaceStats>>>>,
    /// Where they stand in the window.
    pub places: Places,
}

impl Meter {
    pub fn of(&self, surface: &str) -> Rc<RefCell<SurfaceStats>> {
        if let Some(held) = self.surfaces.borrow().get(surface) {
            return held.clone();
        }
        let made: Rc<RefCell<SurfaceStats>> = Rc::default();
        let mut surfaces = self.surfaces.borrow_mut();
        surfaces.insert(surface.into(), made.clone());
        made
    }

    pub fn forget(&self, surface: &str) {
        self.surfaces.borrow_mut().remove(surface);
        self.places.forget(surface);
    }

    /// Every surface now. With `reset`, the counts and the longest times start again.
    pub fn read(&self, reset: bool) -> BTreeMap<String, SurfaceStats> {
        let held = self.surfaces.borrow();
        let all = held.iter().map(|(id, one)| {
            let one = &mut *one.borrow_mut();
            let out = one.clone();
            if reset {
                (one.changes, one.draws) = (0, 0);
                for spent in [&mut one.apply, &mut one.layout, &mut one.paint] {
                    spent.longest_us = 0;
                }
            }
            (id.clone(), out)
        });
        all.collect()
    }
}
