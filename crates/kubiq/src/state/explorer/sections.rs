//! The explorer's stacked sections: which are folded, how the height is shared between the open
//! ones, and whether the user shows or hides each one.
//!
//! The folds and the sizes are one global record, written to the interface's preferences
//! (`InterfacePrefs::explorer_sections`). Each lens (rail mode) keeps its own, so a section folded
//! in the Explorer lens can be open in the DB lens. They are the same in every project, and they
//! survive a restart. A size is a weight, not a pixel height: the open sections share the
//! panel's free height in proportion to their weights, so a window resize keeps the ratios.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::state::RailMode;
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

/// The key of a lens's own folds and sizes: its rail mode's id.
pub fn lens_key(mode: RailMode) -> &'static str {
    mode.0.0
}

/// The folds and the sizes of the sections in one lens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SectionState {
    /// The sections the user folded. A folded section draws its heading only.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub folded: BTreeSet<RootKind>,
    /// The weight of each section the user resized. A section with no entry weighs `1.0`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub weights: BTreeMap<RootKind, f32>,
}

/// The folds and the sizes of the explorer's sections, per lens.
///
/// `base` is the record older builds wrote, one for every lens. A lens with no entry of its own
/// reads `base`. The first change in a lens copies `base` into an entry of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExplorerSections {
    /// The state of a lens with no entry of its own. Flat in the file, as it was before lenses.
    #[serde(flatten)]
    pub base: SectionState,
    /// The state of each lens that changed, by `lens_key`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lenses: BTreeMap<String, SectionState>,
}

impl ExplorerSections {
    fn state(&self, lens: &str) -> &SectionState {
        self.lenses.get(lens).unwrap_or(&self.base)
    }

    fn state_mut(&mut self, lens: &str) -> &mut SectionState {
        let base = &self.base;
        self.lenses
            .entry(lens.to_string())
            .or_insert_with(|| base.clone())
    }

    /// Whether a section is folded in a lens.
    pub fn is_folded(&self, lens: &str, root: RootKind) -> bool {
        self.state(lens).folded.contains(&root)
    }

    /// Fold an open section, or open a folded one, in a lens.
    pub fn toggle_fold(&mut self, lens: &str, root: RootKind) {
        let folded = &mut self.state_mut(lens).folded;
        if !folded.remove(&root) {
            folded.insert(root);
        }
    }

    /// Open a section in a lens.
    pub fn unfold(&mut self, lens: &str, root: RootKind) {
        if self.is_folded(lens, root) {
            self.state_mut(lens).folded.remove(&root);
        }
    }

    /// A section's weight in a lens. A missing or unusable value weighs `1.0`.
    pub fn weight(&self, lens: &str, root: RootKind) -> f32 {
        self.state(lens)
            .weights
            .get(&root)
            .copied()
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or(1.0)
    }

    /// The open section after `root` in `shown`: the one the edge under `root` resizes against.
    pub fn open_below(&self, lens: &str, shown: &[RootKind], root: RootKind) -> Option<RootKind> {
        shown
            .iter()
            .skip_while(|r| **r != root)
            .skip(1)
            .copied()
            .find(|r| !self.is_folded(lens, *r))
    }

    /// Move the edge under the open section `above` to the pointer.
    ///
    /// `shown` is the sections in the column, in order, each under a heading. `lead` is the height
    /// above the first heading. `top` and `height` are the column's bounds and `pointer` is the
    /// pointer's height, all in the same pixels. The edge moves between `above` and the next open
    /// section, so the two share the height they had and every other section keeps its size.
    #[allow(clippy::too_many_arguments)]
    pub fn drag_edge(
        &mut self,
        lens: &str,
        shown: &[RootKind],
        above: RootKind,
        lead: f32,
        top: f32,
        height: f32,
        pointer: f32,
    ) {
        let Some(below) = self.open_below(lens, shown, above) else {
            return;
        };
        if self.is_folded(lens, above) {
            return;
        }
        let free = height - lead - HEADING * shown.len() as f32;
        let total: f32 = shown
            .iter()
            .filter(|r| !self.is_folded(lens, **r))
            .map(|r| self.weight(lens, *r))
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
            if !self.is_folded(lens, *root) {
                body_top += self.weight(lens, *root) * per;
            }
        }
        let pair = (self.weight(lens, above) + self.weight(lens, below)) * per;
        if pair < 2.0 * MIN_BODY {
            return;
        }
        let upper = (pointer - body_top).clamp(MIN_BODY, pair - MIN_BODY);
        let state = self.state_mut(lens);
        state.weights.insert(above, upper / per);
        state.weights.insert(below, (pair - upper) / per);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fold_in_one_lens_leaves_the_others_open() {
        let mut s = ExplorerSections::default();
        s.toggle_fold("explorer", RootKind::Queries);
        assert!(s.is_folded("explorer", RootKind::Queries));
        assert!(!s.is_folded("db", RootKind::Queries));
        s.toggle_fold("db", RootKind::Data);
        assert!(!s.is_folded("explorer", RootKind::Data));
        s.unfold("explorer", RootKind::Queries);
        assert!(!s.is_folded("explorer", RootKind::Queries));
    }

    #[test]
    fn weights_are_per_lens() {
        let mut s = ExplorerSections::default();
        let shown = [RootKind::Data, RootKind::Queries];
        let height = 200.0 + 2.0 * HEADING;
        s.drag_edge(
            "db",
            &shown,
            RootKind::Data,
            0.0,
            0.0,
            height,
            HEADING + 150.0,
        );
        assert!(s.weight("db", RootKind::Data) > 1.0);
        assert_eq!(s.weight("explorer", RootKind::Data), 1.0);
    }

    #[test]
    fn the_flat_record_of_older_builds_loads_as_the_default() {
        let old = r#"{"folded":["queries"],"weights":{"files":1.5}}"#;
        let mut s: ExplorerSections = serde_json::from_str(old).expect("loads");
        assert!(s.is_folded("db", RootKind::Queries));
        assert_eq!(s.weight("db", RootKind::Files), 1.5);
        // The first change in a lens starts from the old record, and leaves other lenses on it.
        s.toggle_fold("db", RootKind::Data);
        assert!(s.is_folded("db", RootKind::Queries));
        s.unfold("db", RootKind::Queries);
        assert!(s.is_folded("explorer", RootKind::Queries));
        let back: ExplorerSections =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
