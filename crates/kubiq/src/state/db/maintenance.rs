//! The Maintenance dialog of an advanced PostgreSQL connection: which statement, on what, with
//! which options. State only; `ui/db/maintenance.rs` draws it.
//!
//! The options are `kubiq_db::pg::maintenance`'s own structures, so the footer shows exactly the
//! statement the host renders. An option the server version lacks is never shown: [`Self::has`]
//! asks the version gate. A server whose version the window cannot read shows only what every
//! version has.

use gpui::Entity;
use gpui_component::input::InputState;

use kubiq_db::pg::maintenance::{
    AnalyzeOptions, ClusterOptions, MaintenanceAction, MaintenanceTarget, ReindexOptions,
    VacuumOptions,
};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::ids::DbConnId;

/// The four statements, as the menu and the dialog's choice name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaintKind {
    Vacuum,
    Analyze,
    Reindex,
    Cluster,
}

impl MaintKind {
    pub const ALL: [MaintKind; 4] = [
        MaintKind::Vacuum,
        MaintKind::Analyze,
        MaintKind::Reindex,
        MaintKind::Cluster,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MaintKind::Vacuum => "Vacuum",
            MaintKind::Analyze => "Analyze",
            MaintKind::Reindex => "Reindex",
            MaintKind::Cluster => "Cluster",
        }
    }

    /// The statements a target takes. `VACUUM`, `ANALYZE` and `CLUSTER` have no schema form.
    pub fn for_target(target: &MaintenanceTarget) -> Vec<MaintKind> {
        match target {
            MaintenanceTarget::Database { .. } | MaintenanceTarget::Table { .. } => {
                Self::ALL.to_vec()
            }
            MaintenanceTarget::Schema { .. } | MaintenanceTarget::Index { .. } => {
                vec![MaintKind::Reindex]
            }
        }
    }
}

/// The `BUFFER_USAGE_LIMIT` choices the dialog offers. `None` is the server's default.
pub const BUFFER_LIMITS: [Option<&str>; 5] = [
    None,
    Some("256kB"),
    Some("2MB"),
    Some("16MB"),
    Some("256MB"),
];

/// The dialog, while it is up.
pub struct MaintenanceDialog {
    pub conn: DbConnId,
    /// The database the job runs in.
    pub database: Option<String>,
    pub target: MaintenanceTarget,
    pub kind: MaintKind,
    pub vacuum: VacuumOptions,
    pub analyze: AnalyzeOptions,
    pub reindex: ReindexOptions,
    pub cluster: ClusterOptions,
    /// The server's version, read from the connection state; [`PgVersion::MIN`] when unknown.
    pub version: PgVersion,
    /// Run was pressed on a statement that locks the table: the danger confirm is up.
    pub confirming: bool,
    /// `REINDEX (TABLESPACE …)`. Made in `build_db_widgets`, where there is a `Window`.
    pub tablespace: Option<Entity<InputState>>,
    /// `CLUSTER … USING …`. Made with the other field.
    pub index: Option<Entity<InputState>>,
    /// What redraws the footer as either field changes. Goes with the dialog.
    pub watch: Vec<gpui::Subscription>,
}

impl MaintenanceDialog {
    pub fn new(
        conn: DbConnId,
        database: Option<String>,
        target: MaintenanceTarget,
        kind: MaintKind,
        version: Option<PgVersion>,
    ) -> Self {
        let kinds = MaintKind::for_target(&target);
        let kind = if kinds.contains(&kind) {
            kind
        } else {
            kinds[0]
        };
        Self {
            conn,
            database,
            target,
            kind,
            vacuum: VacuumOptions::default(),
            analyze: AnalyzeOptions::default(),
            reindex: ReindexOptions::default(),
            cluster: ClusterOptions::default(),
            version: version.unwrap_or(PgVersion::MIN),
            confirming: false,
            tablespace: None,
            index: None,
            watch: Vec::new(),
        }
    }

    /// Whether the server has what `gate` introduced: the dialog shows only what it has.
    pub fn has(&self, gate: PgVersion) -> bool {
        self.version.has(gate)
    }

    /// The statement as chosen. `tablespace` and `index` are the two fields' text.
    pub fn action(&self, tablespace: &str, index: &str) -> MaintenanceAction {
        let text = |t: &str| Some(t.trim().to_string()).filter(|t| !t.is_empty());
        match self.kind {
            MaintKind::Vacuum => MaintenanceAction::Vacuum(self.vacuum.clone()),
            MaintKind::Analyze => MaintenanceAction::Analyze(self.analyze.clone()),
            MaintKind::Reindex => MaintenanceAction::Reindex(ReindexOptions {
                tablespace: text(tablespace),
                ..self.reindex.clone()
            }),
            MaintKind::Cluster => MaintenanceAction::Cluster(ClusterOptions {
                index: text(index),
                ..self.cluster.clone()
            }),
        }
    }

    /// The exact statement, or why it cannot run.
    pub fn statement(&self, tablespace: &str, index: &str) -> Result<String, String> {
        self.action(tablespace, index)
            .render(&self.target, self.version)
    }

    /// The `PARALLEL` stepper: `None` (the default) below 0, then 0 to 1024.
    pub fn step_parallel(&mut self, up: bool) {
        self.vacuum.parallel = match (self.vacuum.parallel, up) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(0), false) => None,
            (Some(n), false) => Some(n - 1),
            (Some(n), true) => Some((n + 1).min(1024)),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> MaintenanceTarget {
        MaintenanceTarget::Table {
            schema: "public".into(),
            name: "audit_log".into(),
        }
    }

    #[test]
    fn a_schema_offers_only_reindex() {
        let schema = MaintenanceTarget::Schema { name: "app".into() };
        let dialog =
            MaintenanceDialog::new(DbConnId::generate(), None, schema, MaintKind::Vacuum, None);
        assert_eq!(dialog.kind, MaintKind::Reindex);
        assert_eq!(dialog.statement("", "").unwrap(), "REINDEX SCHEMA app");
    }

    #[test]
    fn the_footer_statement_follows_the_options() {
        let mut dialog = MaintenanceDialog::new(
            DbConnId::generate(),
            None,
            table(),
            MaintKind::Vacuum,
            PgVersion::from_server_version("16.2"),
        );
        dialog.vacuum.analyze = true;
        assert_eq!(
            dialog.statement("", "").unwrap(),
            "VACUUM (ANALYZE) public.audit_log"
        );
        dialog.kind = MaintKind::Cluster;
        assert_eq!(
            dialog.statement("", " audit_log_at ").unwrap(),
            "CLUSTER public.audit_log USING audit_log_at"
        );
        assert!(dialog.action("", "").locks_out());
    }

    #[test]
    fn an_unknown_version_hides_every_gated_option() {
        let dialog =
            MaintenanceDialog::new(DbConnId::generate(), None, table(), MaintKind::Vacuum, None);
        assert!(!dialog.has(kubiq_db::pg::version::SKIP_LOCKED));
    }

    #[test]
    fn the_parallel_stepper_starts_at_the_default() {
        let mut dialog =
            MaintenanceDialog::new(DbConnId::generate(), None, table(), MaintKind::Vacuum, None);
        dialog.step_parallel(false);
        assert_eq!(dialog.vacuum.parallel, None);
        dialog.step_parallel(true);
        dialog.step_parallel(true);
        assert_eq!(dialog.vacuum.parallel, Some(1));
        dialog.step_parallel(false);
        dialog.step_parallel(false);
        assert_eq!(dialog.vacuum.parallel, None);
    }
}
