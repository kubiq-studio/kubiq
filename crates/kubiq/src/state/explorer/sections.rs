//! The explorer's stacked sections: which are folded, how the height is shared between the open
//! ones, and whether the user shows or hides each one.
//!
//! The folds and the sizes are one global record, written to the interface's preferences
//! (`InterfacePrefs::explorer_sections`). So they are the same in every mode and every project,
//! and they survive a restart. A size is a weight, not a pixel height: the open sections share the
//! panel's free height in proportion to their weights, so a window resize keeps the ratios.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::state::node::RootKind;

/// The height of a section's heading, in pixels.
pub const HEADING: f32 = 24.0;
/// The height of the filter field when it sits above the sections, in pixels.
pub const FIELD: f32 = 28.0;
/// The smallest height a drag leaves an open section, in pixels.
pub const MIN_BODY: f32 = 48.0;

/// Whether the explorer shows a section. A setting, per section (`UiSettings::explorer_sections`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionShow {
    /// The section shows when the mode that owns it is enabled. The default.
    #[default]
    Auto,
    /// The section shows when the mode that owns it is disabled too.
    Show,
    /// The section never shows.
    Hide,
}

impl SectionShow {
    /// Every choice, in the order the settings page draws them.
    pub const ALL: [SectionShow; 3] = [SectionShow::Auto, SectionShow::Show, SectionShow::Hide];

    /// The label on the settings page.
    pub fn label(self) -> &'static str {
        match self {
            SectionShow::Auto => "Auto",
            SectionShow::Show => "Show",
            SectionShow::Hide => "Hide",
        }
    }

    /// Whether the section shows, given whether the mode that owns it is enabled.
    pub fn shows(self, mode_enabled: bool) -> bool {
        match self {
            SectionShow::Auto => mode_enabled,
            SectionShow::Show => true,
            SectionShow::Hide => false,
        }
    }
}

/// The folds and the sizes of the explorer's sections.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExplorerSections {
    /// The sections the user folded. A folded section draws its heading only.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub folded: BTreeSet<RootKind>,
    /// The weight of each section the user resized. A section with no entry weighs `1.0`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub weights: BTreeMap<RootKind, f32>,
}

impl ExplorerSections {
    /// Whether a section is folded.
    pub fn is_folded(&self, root: RootKind) -> bool {
        self.folded.contains(&root)
    }

    /// Fold an open section, or open a folded one.
    pub fn toggle_fold(&mut self, root: RootKind) {
        if !self.folded.remove(&root) {
            self.folded.insert(root);
        }
    }

    /// A section's weight. A missing or unusable value weighs `1.0`.
    pub fn weight(&self, root: RootKind) -> f32 {
        self.weights
            .get(&root)
            .copied()
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(1.0)
    }

    /// The open section after `root` in `shown`: the one the edge under `root` resizes against.
    pub fn open_below(&self, shown: &[RootKind], root: RootKind) -> Option<RootKind> {
        shown
            .iter()
            .skip_while(|r| **r != root)
            .skip(1)
            .copied()
            .find(|r| !self.is_folded(*r))
    }

    /// Move the edge under the open section `above` to the pointer.
    ///
    /// `shown` is the sections in the column, in order, each under a heading. `lead` is the height
    /// above the first heading. `top` and `height` are the column's bounds and `pointer` is the
    /// pointer's height, all in the same pixels. The edge moves between `above` and the next open
    /// section, so the two share the height they had and every other section keeps its size.
    pub fn drag_edge(
        &mut self,
        shown: &[RootKind],
        above: RootKind,
        lead: f32,
        top: f32,
        height: f32,
        pointer: f32,
    ) {
        let Some(below) = self.open_below(shown, above) else {
            return;
        };
        if self.is_folded(above) {
            return;
        }
        let free = height - lead - HEADING * shown.len() as f32;
        let total: f32 = shown
            .iter()
            .filter(|r| !self.is_folded(**r))
            .map(|r| self.weight(*r))
            .sum();
        if free <= 0.0 || total <= 0.0 {
            return;
        }
        let per = free / total;
        // The top of `above`'s body: every heading down to its own, and every open body above it.
        let mut body_top = top + lead;
        for root in shown {
            body_top += HEADING;
            if *root == above {
                break;
            }
            if !self.is_folded(*root) {
                body_top += self.weight(*root) * per;
            }
        }
        let pair = (self.weight(above) + self.weight(below)) * per;
        if pair < 2.0 * MIN_BODY {
            return;
        }
        let upper = (pointer - body_top).clamp(MIN_BODY, pair - MIN_BODY);
        self.weights.insert(above, upper / per);
        self.weights.insert(below, (pair - upper) / per);
    }
}
