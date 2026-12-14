//! Maintenance: `VACUUM`, `ANALYZE`, `REINDEX` and `CLUSTER`, as option structures and one pure
//! builder each.
//!
//! The builder takes the server version. An option the server lacks is an error that names the
//! option and the first release that has it ([`version::too_old`]). A pair of options the server
//! refuses together is an error too, so the statement a dialog shows is one that can run. None of
//! these statements may run inside a transaction block: the host runs them in autocommit on an
//! admin session of their own.

use serde::{Deserialize, Serialize};

use super::version::{self, PgVersion};
use super::{qualified, quote_ident, quote_literal};

/// What a maintenance statement acts on.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MaintenanceTarget {
    /// The whole database. The session must be connected to it.
    Database {
        name: String,
    },
    Schema {
        name: String,
    },
    /// A table or a materialized view.
    Table {
        schema: String,
        name: String,
    },
    Index {
        schema: String,
        name: String,
    },
}

impl MaintenanceTarget {
    /// The target as a dialog names it: `public.audit_log`, `database shop`.
    pub fn label(&self) -> String {
        match self {
            MaintenanceTarget::Database { name } => format!("database {name}"),
            MaintenanceTarget::Schema { name } => format!("schema {name}"),
            MaintenanceTarget::Table { schema, name }
            | MaintenanceTarget::Index { schema, name } => {
                format!("{schema}.{name}")
            }
        }
    }
}

/// `INDEX_CLEANUP`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IndexCleanup {
    Auto,
    On,
    Off,
}

impl IndexCleanup {
    fn sql(self) -> &'static str {
        match self {
            IndexCleanup::Auto => "AUTO",
            IndexCleanup::On => "ON",
            IndexCleanup::Off => "OFF",
        }
    }
}

/// `VACUUM`'s options. `None` leaves an option at the server's default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct VacuumOptions {
    pub full: bool,
    pub freeze: bool,
    pub verbose: bool,
    pub analyze: bool,
    pub disable_page_skipping: bool,
    pub skip_locked: bool,
    pub index_cleanup: Option<IndexCleanup>,
    pub process_toast: Option<bool>,
    pub truncate: Option<bool>,
    /// Parallel index workers, 0 to 1024. `0` turns parallel vacuum off.
    pub parallel: Option<u16>,
    /// A size with an optional unit: `256kB`, `2MB`, `0`.
    pub buffer_usage_limit: Option<String>,
}

/// `ANALYZE`'s options.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct AnalyzeOptions {
    pub verbose: bool,
    pub skip_locked: bool,
}

/// `REINDEX`'s options. The target says `INDEX`, `TABLE`, `SCHEMA` or `DATABASE`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ReindexOptions {
    pub concurrently: bool,
    pub verbose: bool,
    /// Move the rebuilt indexes to this tablespace.
    pub tablespace: Option<String>,
}

/// `CLUSTER`'s options.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ClusterOptions {
    pub verbose: bool,
    /// The index to order the table by, in the table's schema. `None`: the one it was last
    /// clustered on.
    pub index: Option<String>,
}

/// One maintenance statement, with its options.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MaintenanceAction {
    Vacuum(VacuumOptions),
    Analyze(AnalyzeOptions),
    Reindex(ReindexOptions),
    Cluster(ClusterOptions),
}

impl MaintenanceAction {
    /// The verb as a menu and a dialog name it.
    pub fn verb(&self) -> &'static str {
        match self {
            MaintenanceAction::Vacuum(_) => "Vacuum",
            MaintenanceAction::Analyze(_) => "Analyze",
            MaintenanceAction::Reindex(_) => "Reindex",
            MaintenanceAction::Cluster(_) => "Cluster",
        }
    }

    /// Whether the statement takes a lock that blocks reads and writes for its whole run:
    /// `VACUUM FULL`, `REINDEX` without `CONCURRENTLY`, and `CLUSTER`. The interface confirms one.
    pub fn locks_out(&self) -> bool {
        match self {
            MaintenanceAction::Vacuum(o) => o.full,
            MaintenanceAction::Analyze(_) => false,
            MaintenanceAction::Reindex(o) => !o.concurrently,
            MaintenanceAction::Cluster(_) => true,
        }
    }

    /// The statement, for `target` on a server of `version`.
    pub fn render(&self, target: &MaintenanceTarget, version: PgVersion) -> Result<String, String> {
        if !version.has(PgVersion::MIN) {
            return Err(version::too_old("Maintenance", PgVersion::MIN, version));
        }
        match self {
            MaintenanceAction::Vacuum(o) => render_vacuum(o, target, version),
            MaintenanceAction::Analyze(o) => render_analyze(o, target, version),
            MaintenanceAction::Reindex(o) => render_reindex(o, target, version),
            MaintenanceAction::Cluster(o) => render_cluster(o, target),
        }
    }
}

/// `VACUUM` and `ANALYZE` take a table or the whole database.
fn relation(verb: &str, target: &MaintenanceTarget) -> Result<Option<String>, String> {
    match target {
        MaintenanceTarget::Database { .. } => Ok(None),
        MaintenanceTarget::Table { schema, name } => Ok(Some(qualified(schema, name))),
        MaintenanceTarget::Schema { .. } => {
            Err(format!("{verb} takes a table or a database, not a schema"))
        }
        MaintenanceTarget::Index { .. } => {
            Err(format!("{verb} takes a table or a database, not an index"))
        }
    }
}

fn gate(on: bool, option: &str, at: PgVersion, server: PgVersion) -> Result<(), String> {
    if on && !server.has(at) {
        return Err(version::too_old(option, at, server));
    }
    Ok(())
}

/// A size `BUFFER_USAGE_LIMIT` reads: digits, then `kB`, `MB`, `GB` or `TB`, or nothing.
fn buffer_size(text: &str) -> Result<String, String> {
    let text = text.trim();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let unit = text[digits..].trim();
    if digits == 0 || !matches!(unit, "" | "kB" | "MB" | "GB" | "TB") {
        return Err(format!(
            "BUFFER_USAGE_LIMIT takes a size such as 256kB or 2MB, not '{text}'"
        ));
    }
    Ok(text.to_string())
}

/// `VACUUM [(options)] [schema.table]`.
pub fn render_vacuum(
    o: &VacuumOptions,
    target: &MaintenanceTarget,
    v: PgVersion,
) -> Result<String, String> {
    let on = relation("VACUUM", target)?;
    gate(
        o.disable_page_skipping,
        "DISABLE_PAGE_SKIPPING",
        version::DISABLE_PAGE_SKIPPING,
        v,
    )?;
    gate(o.skip_locked, "SKIP_LOCKED", version::SKIP_LOCKED, v)?;
    match o.index_cleanup {
        Some(IndexCleanup::Auto) => {
            gate(true, "INDEX_CLEANUP AUTO", version::INDEX_CLEANUP_AUTO, v)?
        }
        Some(_) => gate(true, "INDEX_CLEANUP", version::INDEX_CLEANUP, v)?,
        None => {}
    }
    gate(
        o.process_toast.is_some(),
        "PROCESS_TOAST",
        version::PROCESS_TOAST,
        v,
    )?;
    gate(o.truncate.is_some(), "TRUNCATE", version::TRUNCATE, v)?;
    gate(o.parallel.is_some(), "PARALLEL", version::PARALLEL, v)?;
    gate(
        o.buffer_usage_limit.is_some(),
        "BUFFER_USAGE_LIMIT",
        version::BUFFER_USAGE_LIMIT,
        v,
    )?;
    if o.full {
        if o.parallel.is_some_and(|n| n > 0) {
            return Err("VACUUM FULL cannot run in parallel".into());
        }
        if o.disable_page_skipping {
            return Err("DISABLE_PAGE_SKIPPING cannot be used with FULL".into());
        }
        if o.buffer_usage_limit.is_some() {
            return Err("BUFFER_USAGE_LIMIT cannot be used with FULL".into());
        }
        if o.process_toast == Some(false) {
            return Err("PROCESS_TOAST cannot be off with FULL".into());
        }
    }
    let mut opts: Vec<String> = [
        (o.full, "FULL"),
        (o.freeze, "FREEZE"),
        (o.verbose, "VERBOSE"),
        (o.analyze, "ANALYZE"),
        (o.disable_page_skipping, "DISABLE_PAGE_SKIPPING"),
        (o.skip_locked, "SKIP_LOCKED"),
    ]
    .iter()
    .filter(|(set, _)| *set)
    .map(|(_, word)| word.to_string())
    .collect();
    if let Some(cleanup) = o.index_cleanup {
        opts.push(format!("INDEX_CLEANUP {}", cleanup.sql()));
    }
    if let Some(toast) = o.process_toast {
        opts.push(format!(
            "PROCESS_TOAST {}",
            if toast { "true" } else { "false" }
        ));
    }
    if let Some(truncate) = o.truncate {
        opts.push(format!(
            "TRUNCATE {}",
            if truncate { "true" } else { "false" }
        ));
    }
    if let Some(n) = o.parallel {
        if n > 1024 {
            return Err(format!("PARALLEL takes 0 to 1024 workers, not {n}"));
        }
        opts.push(format!("PARALLEL {n}"));
    }
    if let Some(size) = &o.buffer_usage_limit {
        opts.push(format!(
            "BUFFER_USAGE_LIMIT {}",
            quote_literal(&buffer_size(size)?)
        ));
    }
    Ok(statement("VACUUM", &opts, None, on))
}

/// `ANALYZE [(options)] [schema.table]`. Before 11 `VERBOSE` is the bare key word.
pub fn render_analyze(
    o: &AnalyzeOptions,
    target: &MaintenanceTarget,
    v: PgVersion,
) -> Result<String, String> {
    let on = relation("ANALYZE", target)?;
    gate(o.skip_locked, "SKIP_LOCKED", version::SKIP_LOCKED, v)?;
    if !v.has(version::ANALYZE_OPTIONS) {
        let verb = if o.verbose {
            "ANALYZE VERBOSE"
        } else {
            "ANALYZE"
        };
        return Ok(statement(verb, &[], None, on));
    }
    let opts: Vec<String> = [(o.verbose, "VERBOSE"), (o.skip_locked, "SKIP_LOCKED")]
        .iter()
        .filter(|(set, _)| *set)
        .map(|(_, word)| word.to_string())
        .collect();
    Ok(statement("ANALYZE", &opts, None, on))
}

/// `REINDEX [(options)] INDEX|TABLE|SCHEMA|DATABASE [CONCURRENTLY] name`.
pub fn render_reindex(
    o: &ReindexOptions,
    target: &MaintenanceTarget,
    v: PgVersion,
) -> Result<String, String> {
    gate(o.verbose, "REINDEX VERBOSE", version::REINDEX_VERBOSE, v)?;
    gate(
        o.concurrently,
        "REINDEX CONCURRENTLY",
        version::REINDEX_CONCURRENTLY,
        v,
    )?;
    gate(
        o.tablespace.is_some(),
        "TABLESPACE",
        version::REINDEX_TABLESPACE,
        v,
    )?;
    let (kind, name) = match target {
        MaintenanceTarget::Index { schema, name } => ("INDEX", qualified(schema, name)),
        MaintenanceTarget::Table { schema, name } => ("TABLE", qualified(schema, name)),
        MaintenanceTarget::Schema { name } => ("SCHEMA", quote_ident(name)),
        MaintenanceTarget::Database { name } => ("DATABASE", quote_ident(name)),
    };
    let mut opts = Vec::new();
    if o.verbose {
        opts.push("VERBOSE".to_string());
    }
    if let Some(space) = &o.tablespace {
        let space = space.trim();
        if space.is_empty() {
            return Err("TABLESPACE needs a tablespace name".into());
        }
        opts.push(format!("TABLESPACE {}", quote_ident(space)));
    }
    let kind = match o.concurrently {
        true => format!("{kind} CONCURRENTLY"),
        false => kind.to_string(),
    };
    Ok(statement("REINDEX", &opts, Some(&kind), Some(name)))
}

/// `CLUSTER [VERBOSE] [schema.table [USING index]]`. The bare key word reads on every version.
pub fn render_cluster(o: &ClusterOptions, target: &MaintenanceTarget) -> Result<String, String> {
    let verb = if o.verbose {
        "CLUSTER VERBOSE"
    } else {
        "CLUSTER"
    };
    let index = o.index.as_deref().map(str::trim).filter(|i| !i.is_empty());
    match target {
        MaintenanceTarget::Database { .. } => match index {
            Some(_) => Err("CLUSTER of a whole database takes no index".into()),
            None => Ok(verb.to_string()),
        },
        MaintenanceTarget::Table { schema, name } => {
            let mut sql = format!("{verb} {}", qualified(schema, name));
            if let Some(index) = index {
                sql.push_str(&format!(" USING {}", quote_ident(index)));
            }
            Ok(sql)
        }
        MaintenanceTarget::Schema { .. } => {
            Err("CLUSTER takes a table or a database, not a schema".into())
        }
        MaintenanceTarget::Index { .. } => {
            Err("CLUSTER takes a table and its index in the options, not an index".into())
        }
    }
}

fn statement(verb: &str, opts: &[String], kind: Option<&str>, on: Option<String>) -> String {
    let mut sql = verb.to_string();
    if !opts.is_empty() {
        sql.push_str(&format!(" ({})", opts.join(", ")));
    }
    if let Some(kind) = kind {
        sql.push(' ');
        sql.push_str(kind);
    }
    if let Some(on) = on {
        sql.push(' ');
        sql.push_str(&on);
    }
    sql
}

/// One server message a statement sent while it ran: `NOTICE`, `INFO`, `WARNING`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgNotice {
    /// The severity as the server names it.
    pub severity: String,
    pub message: String,
}

impl PgNotice {
    /// `INFO: vacuuming "shop.public.audit_log"`. A line with no severity is a tool's own output
    /// line (a backup or a restore), shown as it is.
    pub fn line(&self) -> String {
        if self.severity.is_empty() {
            return self.message.clone();
        }
        format!("{}: {}", self.severity, self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V16: PgVersion = PgVersion(160002);
    const V12: PgVersion = PgVersion(120010);

    fn table() -> MaintenanceTarget {
        MaintenanceTarget::Table {
            schema: "public".into(),
            name: "audit_log".into(),
        }
    }

    fn db() -> MaintenanceTarget {
        MaintenanceTarget::Database {
            name: "shop".into(),
        }
    }

    #[test]
    fn vacuum_writes_its_options_in_order() {
        let plain = MaintenanceAction::Vacuum(VacuumOptions::default());
        assert_eq!(
            plain.render(&table(), V16).unwrap(),
            "VACUUM public.audit_log"
        );
        assert_eq!(plain.render(&db(), V16).unwrap(), "VACUUM");
        let o = VacuumOptions {
            verbose: true,
            analyze: true,
            skip_locked: true,
            index_cleanup: Some(IndexCleanup::Auto),
            process_toast: Some(false),
            truncate: Some(false),
            parallel: Some(4),
            buffer_usage_limit: Some("2MB".into()),
            ..VacuumOptions::default()
        };
        assert_eq!(
            render_vacuum(&o, &table(), V16).unwrap(),
            "VACUUM (VERBOSE, ANALYZE, SKIP_LOCKED, INDEX_CLEANUP AUTO, PROCESS_TOAST false, \
             TRUNCATE false, PARALLEL 4, BUFFER_USAGE_LIMIT '2MB') public.audit_log"
        );
        let full = VacuumOptions {
            full: true,
            freeze: true,
            ..VacuumOptions::default()
        };
        let quoted = MaintenanceTarget::Table {
            schema: "Sales".into(),
            name: "order".into(),
        };
        assert_eq!(
            render_vacuum(&full, &quoted, V16).unwrap(),
            "VACUUM (FULL, FREEZE) \"Sales\".\"order\""
        );
    }

    #[test]
    fn an_option_the_server_lacks_names_its_release() {
        let o = VacuumOptions {
            parallel: Some(2),
            ..VacuumOptions::default()
        };
        assert_eq!(
            render_vacuum(&o, &table(), V12).unwrap_err(),
            "PARALLEL needs PostgreSQL 13 or later; the server is 12"
        );
        let o = VacuumOptions {
            index_cleanup: Some(IndexCleanup::Auto),
            ..VacuumOptions::default()
        };
        assert!(render_vacuum(&o, &table(), V12).unwrap_err().contains("14"));
        let o = VacuumOptions {
            index_cleanup: Some(IndexCleanup::Off),
            ..VacuumOptions::default()
        };
        assert!(render_vacuum(&o, &table(), V12).is_ok());
        let o = VacuumOptions {
            buffer_usage_limit: Some("256kB".into()),
            ..VacuumOptions::default()
        };
        assert!(
            render_vacuum(&o, &table(), PgVersion(150004))
                .unwrap_err()
                .contains("16")
        );
        let r = ReindexOptions {
            tablespace: Some("fast".into()),
            ..ReindexOptions::default()
        };
        assert!(
            render_reindex(&r, &table(), V12)
                .unwrap_err()
                .contains("TABLESPACE")
        );
        let r = ReindexOptions {
            concurrently: true,
            ..ReindexOptions::default()
        };
        assert!(render_reindex(&r, &table(), PgVersion(110000)).is_err());
        assert!(
            MaintenanceAction::Analyze(AnalyzeOptions::default())
                .render(&table(), PgVersion(80400))
                .is_err()
        );
    }

    #[test]
    fn options_the_server_refuses_together_are_refused() {
        let full = |o: VacuumOptions| VacuumOptions { full: true, ..o };
        for o in [
            full(VacuumOptions {
                parallel: Some(2),
                ..VacuumOptions::default()
            }),
            full(VacuumOptions {
                disable_page_skipping: true,
                ..VacuumOptions::default()
            }),
            full(VacuumOptions {
                buffer_usage_limit: Some("1MB".into()),
                ..VacuumOptions::default()
            }),
        ] {
            assert!(render_vacuum(&o, &table(), V16).is_err(), "{o:?}");
        }
        let bad = VacuumOptions {
            buffer_usage_limit: Some("lots".into()),
            ..VacuumOptions::default()
        };
        assert!(render_vacuum(&bad, &table(), V16).is_err());
        let many = VacuumOptions {
            parallel: Some(2000),
            ..VacuumOptions::default()
        };
        assert!(render_vacuum(&many, &table(), V16).is_err());
    }

    #[test]
    fn vacuum_and_analyze_take_no_schema() {
        let schema = MaintenanceTarget::Schema {
            name: "public".into(),
        };
        assert!(render_vacuum(&VacuumOptions::default(), &schema, V16).is_err());
        assert!(render_analyze(&AnalyzeOptions::default(), &schema, V16).is_err());
        assert!(render_cluster(&ClusterOptions::default(), &schema).is_err());
    }

    #[test]
    fn analyze_before_11_uses_the_bare_key_word() {
        let o = AnalyzeOptions {
            verbose: true,
            ..AnalyzeOptions::default()
        };
        assert_eq!(
            render_analyze(&o, &table(), PgVersion(100012)).unwrap(),
            "ANALYZE VERBOSE public.audit_log"
        );
        let o = AnalyzeOptions {
            verbose: true,
            skip_locked: true,
        };
        assert_eq!(
            render_analyze(&o, &table(), V16).unwrap(),
            "ANALYZE (VERBOSE, SKIP_LOCKED) public.audit_log"
        );
    }

    #[test]
    fn reindex_names_its_kind() {
        let o = ReindexOptions {
            concurrently: true,
            verbose: true,
            tablespace: Some("fast".into()),
        };
        assert_eq!(
            render_reindex(&o, &table(), V16).unwrap(),
            "REINDEX (VERBOSE, TABLESPACE fast) TABLE CONCURRENTLY public.audit_log"
        );
        let plain = ReindexOptions::default();
        assert_eq!(
            render_reindex(&plain, &db(), V16).unwrap(),
            "REINDEX DATABASE shop"
        );
        let index = MaintenanceTarget::Index {
            schema: "public".into(),
            name: "audit_log_pkey".into(),
        };
        assert_eq!(
            render_reindex(&plain, &index, V16).unwrap(),
            "REINDEX INDEX public.audit_log_pkey"
        );
        let schema = MaintenanceTarget::Schema { name: "app".into() };
        assert_eq!(
            render_reindex(&plain, &schema, V16).unwrap(),
            "REINDEX SCHEMA app"
        );
    }

    #[test]
    fn cluster_orders_by_an_index() {
        let o = ClusterOptions {
            verbose: true,
            index: Some("audit_log_at".into()),
        };
        assert_eq!(
            render_cluster(&o, &table()).unwrap(),
            "CLUSTER VERBOSE public.audit_log USING audit_log_at"
        );
        assert_eq!(
            render_cluster(&ClusterOptions::default(), &db()).unwrap(),
            "CLUSTER"
        );
        assert!(render_cluster(&o, &db()).is_err());
    }

    #[test]
    fn the_locking_statements_are_marked() {
        use MaintenanceAction::*;
        assert!(!Vacuum(VacuumOptions::default()).locks_out());
        assert!(
            Vacuum(VacuumOptions {
                full: true,
                ..VacuumOptions::default()
            })
            .locks_out()
        );
        assert!(Reindex(ReindexOptions::default()).locks_out());
        assert!(
            !Reindex(ReindexOptions {
                concurrently: true,
                ..ReindexOptions::default()
            })
            .locks_out()
        );
        assert!(Cluster(ClusterOptions::default()).locks_out());
        assert!(!Analyze(AnalyzeOptions::default()).locks_out());
    }
}
