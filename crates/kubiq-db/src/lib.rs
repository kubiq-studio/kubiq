//! kubiq-db — the database engine: connection configs, typed values, SQL analysis and the
//! read-only check, edit rendering and, behind the `drivers` feature, the five engines. A leaf:
//! it names no Kubiq crate and draws nothing.
//!
//! | Part | Modules | Feature |
//! |---|---|---|
//! | Model | [`model`], [`plan`], [`dbml`] | default |
//! | Advanced mode | [`admin`] (the engine enums), [`pg`] | default |
//! | Pure engine | [`conn`], [`value`], [`sql`], [`edit`], [`dbml::to_dbml`] | default |
//! | Drivers | `driver` | `drivers` |
//!
//! The statement log is `tracing` under the target `kubiq_db::sql`.

pub mod admin;
pub mod conn;
pub mod dbml;
pub mod doc;
#[cfg(feature = "drivers")]
pub mod driver;
pub mod edit;
pub mod model;
pub mod mssql;
pub mod pg;
pub mod plan;
pub mod sql;
pub mod value;

pub use model::{
    ColumnMeta, DbError, DbObject, ExecOptions, ExecOutcome, ObjectKind, PartKind, Result,
    ResultSet, TablePart, TableRef,
};
pub use plan::{ExplainOptions, Plan, PlanFormat, PlanNode};
