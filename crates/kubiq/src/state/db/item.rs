//! The object tab (`inbox-unified-explorer` §7.1): one centre tab per database object, with the
//! subtabs Data, Structure and DDL that the object serves.
//!
//! **The tab adds no state of its own.** Its key is the key of the state it draws:
//!
//! - A relation (a table, a view, a synonym) is a table tab's state, keyed `db:…`
//!   (`db_table_key`). Data is its grid. Structure is its property views (General, Columns,
//!   Constraints, Indexes, Privileges, Statistics), with their own view strip. DDL is its SQL view.
//!   Structure and DDL need a connection that serves the table properties.
//! - Any other object of an advanced PostgreSQL connection (a database, a schema, a sequence, a
//!   function, and a view's own properties) is an object panel's state, keyed `dbobject:…`
//!   (`db_object_key`). It has no Data. Structure is its General, Definition and Privileges views.
//!   DDL is its SQL view.
//!
//! **The active subtab is the state's own view** (`DbTableTab::view`, `DbObjectTab::view`), so it
//! lives in the project's DB state and never in the tab key.

use super::DbState;
use super::object::{ObjectView, db_object_from_key};
use super::table::TableView;
use kubiq_proto::db::AdminFeature;

/// One subtab of the object tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectFacet {
    Data,
    Structure,
    Ddl,
}

impl ObjectFacet {
    pub fn label(self) -> &'static str {
        match self {
            ObjectFacet::Data => "Data",
            ObjectFacet::Structure => "Structure",
            ObjectFacet::Ddl => "DDL",
        }
    }

    /// The subtab a table tab's view is on.
    pub fn of_table(view: TableView) -> Self {
        match view {
            TableView::Data => ObjectFacet::Data,
            TableView::Sql => ObjectFacet::Ddl,
            _ => ObjectFacet::Structure,
        }
    }

    /// The subtab an object panel's view is on.
    pub fn of_object(view: ObjectView) -> Self {
        match view {
            ObjectView::Sql => ObjectFacet::Ddl,
            _ => ObjectFacet::Structure,
        }
    }

    /// The table view this subtab shows, from the view on screen: Structure keeps a structure
    /// view, and else opens on General.
    pub fn table_view(self, now: TableView) -> TableView {
        match self {
            ObjectFacet::Data => TableView::Data,
            ObjectFacet::Ddl => TableView::Sql,
            ObjectFacet::Structure if ObjectFacet::of_table(now) == self => now,
            ObjectFacet::Structure => TableView::General,
        }
    }

    /// The object view this subtab shows, from the view on screen, on [`Self::table_view`]'s
    /// terms. An object has no Data: it shows Structure.
    pub fn object_view(self, now: ObjectView) -> ObjectView {
        match self {
            ObjectFacet::Ddl => ObjectView::Sql,
            _ if ObjectFacet::of_object(now) == ObjectFacet::Structure => now,
            _ => ObjectView::General,
        }
    }
}

/// Whether `key` names an object tab: a table tab's key or an object panel's.
pub fn is_item_key(key: &str) -> bool {
    super::db_table_from_key(key).is_some() || db_object_from_key(key).is_some()
}

/// The subtabs the object tab `key` shows, in order. A table on a connection that serves no table
/// properties shows Data only, unless its property batch still holds changes to show.
pub fn facets(db: &DbState, key: &str) -> Vec<ObjectFacet> {
    if let Some(tab) = db.table_tab(key) {
        let served = db
            .connection(tab.conn)
            .is_some_and(|conn| conn.serves(AdminFeature::TableProps));
        if served || tab.batch_dirty() {
            return vec![ObjectFacet::Data, ObjectFacet::Structure, ObjectFacet::Ddl];
        }
        return vec![ObjectFacet::Data];
    }
    if db.object_tab(key).is_some() {
        return vec![ObjectFacet::Structure, ObjectFacet::Ddl];
    }
    Vec::new()
}

/// The subtab on screen in the object tab `key`.
pub fn active(db: &DbState, key: &str) -> Option<ObjectFacet> {
    let shown = facets(db, key);
    let facet = match (db.table_tab(key), db.object_tab(key)) {
        (Some(tab), _) => ObjectFacet::of_table(tab.view),
        (None, Some(tab)) => ObjectFacet::of_object(tab.view),
        (None, None) => return None,
    };
    Some(if shown.contains(&facet) {
        facet
    } else {
        ObjectFacet::Data
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_view_belongs_to_one_facet() {
        assert_eq!(ObjectFacet::of_table(TableView::Data), ObjectFacet::Data);
        assert_eq!(ObjectFacet::of_table(TableView::Sql), ObjectFacet::Ddl);
        for view in [
            TableView::General,
            TableView::Columns,
            TableView::Constraints,
            TableView::Indexes,
            TableView::Privileges,
            TableView::Statistics,
        ] {
            assert_eq!(ObjectFacet::of_table(view), ObjectFacet::Structure);
        }
        assert_eq!(ObjectFacet::of_object(ObjectView::Sql), ObjectFacet::Ddl);
        assert_eq!(
            ObjectFacet::of_object(ObjectView::Definition),
            ObjectFacet::Structure
        );
    }

    /// Structure keeps the structure view on screen, and opens on General from Data or DDL.
    #[test]
    fn structure_keeps_its_inner_view() {
        let s = ObjectFacet::Structure;
        assert_eq!(s.table_view(TableView::Indexes), TableView::Indexes);
        assert_eq!(s.table_view(TableView::Sql), TableView::General);
        assert_eq!(s.table_view(TableView::Data), TableView::General);
        assert_eq!(
            ObjectFacet::Ddl.table_view(TableView::Columns),
            TableView::Sql
        );
        assert_eq!(
            ObjectFacet::Data.table_view(TableView::Sql),
            TableView::Data
        );
        assert_eq!(
            s.object_view(ObjectView::Privileges),
            ObjectView::Privileges
        );
        assert_eq!(s.object_view(ObjectView::Sql), ObjectView::General);
        assert_eq!(
            ObjectFacet::Ddl.object_view(ObjectView::General),
            ObjectView::Sql
        );
    }
}
