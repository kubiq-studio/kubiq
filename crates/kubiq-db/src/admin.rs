//! The advanced mode's engine-neutral payloads. A wire noun is engine-neutral, and its payload is
//! one of these engine enums: each variant holds one engine's own model, and no field is forced
//! into a shape another engine shares.
//!
//! | Enum | PostgreSQL | SQL Server |
//! |---|---|---|
//! | [`AdminBatch`] | [`crate::pg::change::PgChange`] list | [`MsChange`] list |
//! | [`TableProps`] | [`crate::pg::TableProps`] | [`crate::mssql::TableProps`] |
//! | [`Principals`] | [`crate::pg::PgRole`] list | [`MsPrincipals`] |
//!
//! PostgreSQL and SQL Server have an advanced mode. A new engine is a new variant, and every
//! `match` here and in its users is exhaustive, so the compiler names each place it must be
//! served. Pure, like [`crate::pg`] and [`crate::mssql`]: no driver dependency.

use serde::{Deserialize, Serialize};

use crate::conn::DbKind;
use crate::mssql::{self, MsPrincipals, change::MsChange};
use crate::pg;
use crate::pg::change::PgChange;

/// What a rendering is for: the preview (secrets masked) or the statement the host runs.
pub use crate::pg::change::Render;

/// A batch of advanced-mode changes, one engine's. It runs as one unit
/// ([`AdminBatch::is_transactional`] says whether that unit can be a transaction).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminBatch {
    Pg(Vec<PgChange>),
    Ms(Vec<MsChange>),
}

impl AdminBatch {
    /// The engine whose SQL the batch renders to. The host runs it only on a connection of that
    /// engine.
    pub fn engine(&self) -> DbKind {
        match self {
            AdminBatch::Pg(_) => DbKind::Postgres,
            AdminBatch::Ms(_) => DbKind::MsSql,
        }
    }

    /// The count of changes.
    pub fn len(&self) -> usize {
        match self {
            AdminBatch::Pg(changes) => changes.len(),
            AdminBatch::Ms(changes) => changes.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Refuse a batch the engine cannot run as one unit. The error carries the index of the
    /// change at fault. The server-dependent checks of SQL Server
    /// ([`mssql::change::check_server`]) need the server's facts, and the host runs them.
    pub fn validate(&self) -> Result<(), (usize, String)> {
        match self {
            AdminBatch::Pg(changes) => pg::change::validate_batch(changes),
            AdminBatch::Ms(changes) => mssql::change::validate_batch(changes),
        }
    }

    /// The change indexes in the order the batch runs them: the given order for PostgreSQL,
    /// [`mssql::change::run_order`] for SQL Server.
    pub fn run_order(&self) -> Vec<usize> {
        match self {
            AdminBatch::Pg(changes) => (0..changes.len()).collect(),
            AdminBatch::Ms(changes) => mssql::change::run_order(changes),
        }
    }

    /// The statements of the change at `item`, each without its trailing `;`. An index outside
    /// the batch renders nothing.
    pub fn render_item(&self, item: usize, mode: Render) -> Result<Vec<String>, String> {
        match self {
            AdminBatch::Pg(changes) => changes
                .get(item)
                .map_or_else(|| Ok(Vec::new()), |c| pg::change::render(c, mode)),
            AdminBatch::Ms(changes) => mssql::change::render_in_batch(changes, item, mode),
        }
    }

    /// Whether the [`Render::Run`] text of the change at `item` carries a secret (a password).
    pub fn item_carries_secret(&self, item: usize) -> bool {
        match self {
            AdminBatch::Pg(changes) => changes.get(item).is_some_and(pg::change::carries_secret),
            AdminBatch::Ms(changes) => changes.get(item).is_some_and(mssql::change::carries_secret),
        }
    }

    /// Every statement of the batch, in [`AdminBatch::run_order`]. A batch
    /// [`AdminBatch::validate`] refuses is an error.
    pub fn render(&self, mode: Render) -> Result<Vec<String>, String> {
        match self {
            AdminBatch::Pg(changes) => pg::change::render_batch(changes, mode),
            AdminBatch::Ms(changes) => mssql::change::render_batch(changes, mode),
        }
    }

    /// The database that the batch runs in, for a person to read before it runs: `named` by the
    /// caller, else what the run takes with none named. For PostgreSQL that is
    /// [`pg::objects::batch_database`], and for SQL Server a change can move the session
    /// ([`mssql::change::batch_database`]). `configured` is the database of the connection. `None`: the
    /// session keeps the one that it has. An error says why the batch cannot run.
    pub fn runs_in(
        &self,
        named: Option<&str>,
        configured: Option<&str>,
    ) -> Result<Option<String>, String> {
        let some = |name: Option<&str>| name.filter(|n| !n.is_empty()).map(str::to_string);
        let (named, configured) = (some(named), some(configured));
        match self {
            AdminBatch::Pg(changes) => {
                let own = || pg::objects::batch_database(changes).map(str::to_string);
                Ok(named.or_else(own).or(configured))
            }
            AdminBatch::Ms(changes) => {
                let current = named.or(configured);
                let target = mssql::change::batch_database(changes, current.as_deref());
                let target = target.map_err(|(at, e)| format!("change {}: {e}", at + 1))?;
                Ok(target.or(current))
            }
        }
    }

    /// Each database that a change names, once.
    pub fn databases(&self) -> Vec<&str> {
        let all: Vec<_> = match self {
            AdminBatch::Pg(all) => all.iter().filter_map(pg::objects::database_of).collect(),
            AdminBatch::Ms(all) => all.iter().filter_map(mssql::change::database_of).collect(),
        };
        let mut out: Vec<&str> = Vec::new();
        for name in all {
            if !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }

    /// Whether the batch can run inside one transaction.
    pub fn is_transactional(&self) -> bool {
        match self {
            AdminBatch::Pg(changes) => pg::change::batch_is_transactional(changes),
            AdminBatch::Ms(changes) => mssql::change::batch_is_transactional(changes),
        }
    }
}

/// Everything the property tabs show for one table, one engine's. Each engine draws its own set
/// of views. It travels boxed (`Box<TableProps>`), so the size of its largest variant costs
/// nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TableProps {
    Pg(pg::TableProps),
    Ms(mssql::TableProps),
}

impl TableProps {
    /// The engine that read it.
    pub fn engine(&self) -> DbKind {
        match self {
            TableProps::Pg(_) => DbKind::Postgres,
            TableProps::Ms(_) => DbKind::MsSql,
        }
    }

    /// The reverse-engineered DDL of the SQL view.
    pub fn ddl(&self) -> &str {
        match self {
            TableProps::Pg(props) => &props.ddl,
            TableProps::Ms(props) => &props.ddl,
        }
    }

    /// The PostgreSQL properties, when the table is PostgreSQL's.
    pub fn as_pg(&self) -> Option<&pg::TableProps> {
        match self {
            TableProps::Pg(props) => Some(props),
            TableProps::Ms(_) => None,
        }
    }

    /// The SQL Server properties, when the table is SQL Server's.
    pub fn as_ms(&self) -> Option<&mssql::TableProps> {
        match self {
            TableProps::Ms(props) => Some(props),
            TableProps::Pg(_) => None,
        }
    }
}

/// The server's principals for the Roles panel, one engine's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Principals {
    /// Every role of the server.
    Pg(Vec<pg::PgRole>),
    /// The server's logins and server roles, and one database's users and roles.
    Ms(MsPrincipals),
}

impl Principals {
    /// The engine that read them.
    pub fn engine(&self) -> DbKind {
        match self {
            Principals::Pg(_) => DbKind::Postgres,
            Principals::Ms(_) => DbKind::MsSql,
        }
    }

    /// The PostgreSQL roles, when the server is PostgreSQL.
    pub fn as_pg(&self) -> Option<&[pg::PgRole]> {
        match self {
            Principals::Pg(roles) => Some(roles),
            Principals::Ms(_) => None,
        }
    }

    /// The SQL Server principals, when the server is SQL Server.
    pub fn as_ms(&self) -> Option<&MsPrincipals> {
        match self {
            Principals::Ms(principals) => Some(principals),
            Principals::Pg(_) => None,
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
    fn a_batch_names_the_database_that_it_runs_in() {
        let runs = |batch: &AdminBatch, named, own| batch.runs_in(named, own).unwrap();
        let some = |name: &str| Some(name.to_string());
        let table = AdminBatch::Pg(vec![concurrent()]);
        assert_eq!(runs(&table, None, Some("shop")), some("shop"));
        assert_eq!(runs(&table, Some("hr"), Some("shop")), some("hr"));
        assert_eq!(runs(&table, Some(""), None), None);
        assert!(table.databases().is_empty());
        // A change of a database runs in the maintenance database, not in the one of the connection.
        let of = |name: &str| PgChange::DropDatabase {
            name: name.into(),
            force: false,
        };
        let drop = AdminBatch::Pg(vec![of("old"), of("old")]);
        assert_eq!(runs(&drop, None, Some("shop")), some("postgres"));
        assert_eq!(runs(&drop, Some("hr"), Some("shop")), some("hr"));
        assert_eq!(drop.databases(), ["old"]);
        // SQL Server goes to the database whose names a change carries.
        let add = |database: &str| MsChange::AddColumn {
            table: mssql::change::TableTarget {
                database: database.into(),
                schema: "dbo".into(),
                name: "t".into(),
            },
            column: mssql::change::ColumnDef {
                name: "c".into(),
                data_type: "int".into(),
                ..Default::default()
            },
        };
        let ms = AdminBatch::Ms(vec![add("hr")]);
        assert_eq!(runs(&ms, None, Some("shop")), some("hr"));
        assert_eq!(runs(&ms, Some("shop"), None), some("hr"));
        assert_eq!(runs(&ms, None, Some("HR")), some("HR"));
        assert_eq!(ms.databases(), ["hr"]);
        let two = AdminBatch::Ms(vec![add("hr"), add("shop")]);
        assert!(
            two.runs_in(None, None)
                .unwrap_err()
                .starts_with("change 2: ")
        );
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
    fn an_ms_batch_dispatches_to_the_ms_rules_in_run_order() {
        use crate::mssql::change::{LoginSource, MsPassword};
        let drop = MsChange::DropLogin { name: "old".into() };
        let create = MsChange::CreateLogin {
            name: "new".into(),
            source: LoginSource::Password {
                password: MsPassword("s3cret".into()),
                must_change: false,
            },
            options: Default::default(),
        };
        let batch = AdminBatch::Ms(vec![create, drop]);
        assert_eq!(batch.engine(), DbKind::MsSql);
        assert_eq!(batch.len(), 2);
        // a drop runs before a create, whatever the order given
        assert_eq!(batch.run_order(), [1, 0]);
        assert!(batch.validate().is_ok() && batch.is_transactional());
        let preview = batch.render(Render::Preview).unwrap();
        assert_eq!(
            preview.first().map(String::as_str),
            Some("DROP LOGIN [old]")
        );
        assert!(!preview.concat().contains("s3cret"));
        assert!(batch.render_item(0, Render::Run).unwrap()[0].contains("s3cret"));
        assert!(batch.item_carries_secret(0) && !batch.item_carries_secret(1));
        assert!(batch.render_item(2, Render::Run).unwrap().is_empty());
        assert_eq!(AdminBatch::Pg(vec![]).run_order(), Vec::<usize>::new());
    }

    #[test]
    fn ms_props_and_principals_name_their_engine() {
        let props = TableProps::Ms(mssql::TableProps {
            ddl: "CREATE TABLE [dbo].[t] ();".into(),
            ..Default::default()
        });
        assert_eq!(props.engine(), DbKind::MsSql);
        assert_eq!(props.ddl(), "CREATE TABLE [dbo].[t] ();");
        assert!(props.as_pg().is_none() && props.as_ms().is_some());
        let principals = Principals::Ms(MsPrincipals::default());
        assert_eq!(principals.engine(), DbKind::MsSql);
        assert!(principals.as_pg().is_none() && principals.as_ms().is_some());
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
