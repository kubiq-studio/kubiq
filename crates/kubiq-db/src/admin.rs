//! The advanced mode's engine-neutral payloads. A wire noun is engine-neutral, and its payload is
//! one of these engine enums: each variant holds one engine's own model, and no field is forced
//! into a shape another engine shares.
//!
//! | Enum | PostgreSQL |
//! |---|---|
//! | [`AdminBatch`] | [`crate::pg::change::PgChange`] list |
//! | [`TableProps`] | [`crate::pg::TableProps`] |
//! | [`Principals`] | [`crate::pg::PgRole`] list |
//!
//! Only PostgreSQL has an advanced mode today. A new engine is a new variant, and every `match`
//! here and in its users is exhaustive, so the compiler names each place it must be served.
//! Pure, like [`crate::pg`]: no driver dependency.

use serde::{Deserialize, Serialize};

use crate::conn::DbKind;
use crate::pg;
use crate::pg::change::PgChange;

/// What a rendering is for: the preview (secrets masked) or the statement the host runs.
pub use crate::pg::change::Render;

/// A batch of advanced-mode changes, one engine's. It runs as one unit
/// ([`AdminBatch::is_transactional`] says whether that unit can be a transaction).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminBatch {
    Pg(Vec<PgChange>),
}

impl AdminBatch {
    /// The engine whose SQL the batch renders to. The host runs it only on a connection of that
    /// engine.
    pub fn engine(&self) -> DbKind {
        match self {
            AdminBatch::Pg(_) => DbKind::Postgres,
        }
    }

    /// The count of changes.
    pub fn len(&self) -> usize {
        match self {
            AdminBatch::Pg(changes) => changes.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Refuse a batch the engine cannot run as one unit. The error carries the index of the
    /// change at fault.
    pub fn validate(&self) -> Result<(), (usize, String)> {
        match self {
            AdminBatch::Pg(changes) => pg::change::validate_batch(changes),
        }
    }

    /// The statements of the change at `item`, each without its trailing `;`. An index outside
    /// the batch renders nothing.
    pub fn render_item(&self, item: usize, mode: Render) -> Result<Vec<String>, String> {
        match self {
            AdminBatch::Pg(changes) => changes
                .get(item)
                .map_or_else(|| Ok(Vec::new()), |c| pg::change::render(c, mode)),
        }
    }

    /// Whether the [`Render::Run`] text of the change at `item` carries a secret (a password).
    pub fn item_carries_secret(&self, item: usize) -> bool {
        match self {
            AdminBatch::Pg(changes) => changes.get(item).is_some_and(pg::change::carries_secret),
        }
    }

    /// Every statement of the batch, in order. A batch [`AdminBatch::validate`] refuses is an
    /// error.
    pub fn render(&self, mode: Render) -> Result<Vec<String>, String> {
        match self {
            AdminBatch::Pg(changes) => pg::change::render_batch(changes, mode),
        }
    }

    /// Whether the batch can run inside one transaction.
    pub fn is_transactional(&self) -> bool {
        match self {
            AdminBatch::Pg(changes) => pg::change::batch_is_transactional(changes),
        }
    }
}

/// Everything the property tabs show for one table, one engine's. Each engine draws its own set
/// of views.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TableProps {
    Pg(pg::TableProps),
}

impl TableProps {
    /// The engine that read it.
    pub fn engine(&self) -> DbKind {
        match self {
            TableProps::Pg(_) => DbKind::Postgres,
        }
    }

    /// The reverse-engineered DDL of the SQL view.
    pub fn ddl(&self) -> &str {
        match self {
            TableProps::Pg(props) => &props.ddl,
        }
    }

    /// The PostgreSQL properties, when the table is PostgreSQL's.
    pub fn as_pg(&self) -> Option<&pg::TableProps> {
        match self {
            TableProps::Pg(props) => Some(props),
        }
    }
}

/// The server's principals for the Roles panel, one engine's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Principals {
    /// Every role of the server.
    Pg(Vec<pg::PgRole>),
}

impl Principals {
    /// The engine that read them.
    pub fn engine(&self) -> DbKind {
        match self {
            Principals::Pg(_) => DbKind::Postgres,
        }
    }

    /// The PostgreSQL roles, when the server is PostgreSQL.
    pub fn as_pg(&self) -> Option<&[pg::PgRole]> {
        match self {
            Principals::Pg(roles) => Some(roles),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pg::change::{IndexDef, TableTarget};

    fn concurrent() -> PgChange {
        PgChange::CreateIndex {
            table: TableTarget {
                schema: "public".into(),
                name: "orders".into(),
            },
            index: IndexDef {
                columns: vec!["id".into()],
                concurrently: true,
                ..IndexDef::default()
            },
        }
    }

    #[test]
    fn a_pg_batch_dispatches_to_the_pg_rules() {
        let drop = PgChange::DropRole { name: "old".into() };
        let batch = AdminBatch::Pg(vec![drop.clone()]);
        assert_eq!(batch.engine(), DbKind::Postgres);
        assert_eq!(batch.len(), 1);
        assert!(!batch.is_empty() && batch.validate().is_ok() && batch.is_transactional());
        assert_eq!(batch.render(Render::Preview).unwrap(), ["DROP ROLE old"]);
        assert_eq!(
            batch.render_item(0, Render::Run).unwrap(),
            ["DROP ROLE old"]
        );
        assert!(batch.render_item(1, Render::Run).unwrap().is_empty());
        assert!(!batch.item_carries_secret(0));

        let mixed = AdminBatch::Pg(vec![drop, concurrent()]);
        assert_eq!(mixed.validate().unwrap_err().0, 1);
        assert!(mixed.render(Render::Preview).is_err() && !mixed.is_transactional());
    }

    #[test]
    fn props_and_principals_name_their_engine() {
        let props = TableProps::Pg(pg::TableProps {
            ddl: "CREATE TABLE t ();".into(),
            ..Default::default()
        });
        assert_eq!(
            (props.engine(), props.ddl()),
            (DbKind::Postgres, "CREATE TABLE t ();")
        );
        assert!(props.as_pg().is_some());
        let roles = Principals::Pg(vec![pg::PgRole::default()]);
        assert_eq!(roles.engine(), DbKind::Postgres);
        assert_eq!(roles.as_pg().map(<[_]>::len), Some(1));
    }
}
