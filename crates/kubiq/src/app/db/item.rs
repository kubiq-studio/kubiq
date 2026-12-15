//! The object tab's handlers (`PanelKind::DbItem`): the subtab press.
//!
//! The tab draws a table tab's state or an object panel's state (`state/db/item.rs`). Opening one
//! is `open_db_table` or `open_db_object`, and each subtab's gestures are the handlers of that
//! state (`table.rs`, `table_props.rs`, `object.rs`). A subtab is a view of that state.

use super::*;
use crate::state::db::item::ObjectFacet;

impl AppState {
    /// Show the subtab `facet` of the object tab `key`. Structure keeps the structure view on
    /// screen, and else opens on General.
    pub fn db_item_set_facet(&mut self, key: &str, facet: ObjectFacet, cx: &mut Context<Self>) {
        let Some(db) = self.db(cx) else {
            return;
        };
        if let Some(tab) = db.table_tab(key) {
            let view = facet.table_view(tab.view);
            self.db_table_set_view(key, view, cx);
        } else if let Some(tab) = db.object_tab(key) {
            let view = facet.object_view(tab.view);
            self.db_object_set_view(key, view, cx);
        }
    }
}
