//! The extension panel container (`D265`): panels an edition draws, as
//! [`PanelKind::Extension`](crate::state::PanelKind::Extension). A spec's `home` is where its
//! panels open: the centre (a centre tab), or a side region or the bottom dock (a free panel).
//!
//! A panel is named by a **key**: the spec's id, or the id, a `/` and whatever the edition puts
//! after it to tell two panels of one spec apart (`studio.pg/01J…`). A panel opens by a gesture
//! only, of the user or of an agent (`AppState::open_ext_panel`). It belongs to the project and
//! the rail mode it was opened in: it comes back there after a switch, and shows in no other.
//! After a restart no panel comes back. A saved layout carries the key, which gives the panel its
//! position. A spec keeps its panels' state itself (a `gpui::Global`); the dock holds only the key.
//!
//! The order is resolved **once** and cached for the process, never walked in a draw path.

use std::sync::OnceLock;

use gpui::{AnyElement, App, Context, SharedString, Window};

use super::{Registry, SlotId, Slotted, ids};
use crate::app::AppState;
use crate::state::Region;

/// The one group a panel spec is registered in.
pub const GROUPS: &[SlotId] = &[ids::EXT_PANEL];

/// One kind of extension panel.
pub struct ExtPanelSpec {
    /// The key prefix of every panel of this kind.
    pub id: SlotId,
    /// The tab's label, for the panel named `key`.
    pub title: fn(&AppState, &str, &App) -> SharedString,
    /// The panel's body, for the panel named `key`.
    pub render: fn(&AppState, &str, &mut Window, &mut Context<AppState>) -> AnyElement,
    /// Told when the user closes the panel named `key`, so the spec can drop its state.
    pub closed: Option<fn(&mut AppState, &str, &mut Context<AppState>)>,
    /// Where a panel of this kind opens. `Region::Centre` makes it a centre tab, like a
    /// document. A side region or the bottom dock makes it a free panel, which the user can
    /// drag to any region, like a terminal.
    pub home: Region,
}

/// The region a panel named `key` opens in: its spec's home, the centre when the build lacks
/// the spec.
pub fn home(key: &str) -> Region {
    spec(key).map_or(Region::Centre, |spec| spec.home)
}

impl Slotted for ExtPanelSpec {
    fn id(&self) -> SlotId {
        self.id
    }
}

/// Registers a panel spec. The one way in.
pub fn register(reg: &mut Registry<ExtPanelSpec>, spec: ExtPanelSpec) {
    reg.insert(ids::EXT_PANEL, spec);
}

/// The base's own panel specs: the tab of an agent's figure (`crate::ui::conversation::figure`),
/// the tab of an agent's canvas (`crate::ui::conversation::canvas`) and the kitchen sink's demo panel (`crate::ui::sink::ext_demo`).
pub fn base_registry() -> Registry<ExtPanelSpec> {
    let mut reg = Registry::new();
    crate::ui::conversation::figure::panel(&mut reg);
    crate::ui::conversation::canvas::panel(&mut reg);
    crate::ui::notebook::chart::panel(&mut reg);
    crate::ui::spaces::docks::panel(&mut reg);
    crate::ui::sink::ext_demo::panel(&mut reg);
    reg
}

static RESOLVED: OnceLock<Vec<&'static ExtPanelSpec>> = OnceLock::new();

/// Installs the composed registry, before the first window.
///
/// # Panics
/// If the order has already been resolved.
pub fn install(reg: Registry<ExtPanelSpec>) {
    if RESOLVED.set(resolve(reg)).is_err() {
        panic!("ext::panel: the extension panel container was already resolved before install");
    }
}

fn resolve(reg: Registry<ExtPanelSpec>) -> Vec<&'static ExtPanelSpec> {
    let reg: &'static mut Registry<ExtPanelSpec> = Box::leak(Box::new(reg));
    Registry::resolve(reg, GROUPS)
}

/// The spec id a panel key names: everything before the first `/`.
pub fn spec_id(key: &str) -> &str {
    key.split_once('/').map_or(key, |(id, _)| id)
}

/// The spec that draws the panel named `key`.
pub fn spec(key: &str) -> Option<&'static ExtPanelSpec> {
    let id = spec_id(key);
    RESOLVED
        .get_or_init(|| resolve(base_registry()))
        .iter()
        .copied()
        .find(|spec| spec.id.0 == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_its_spec_by_the_part_before_the_first_slash() {
        assert_eq!(spec_id("studio.pg"), "studio.pg");
        assert_eq!(spec_id("studio.pg/conn/1"), "studio.pg");
    }
}
