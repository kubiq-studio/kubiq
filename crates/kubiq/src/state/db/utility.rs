//! The Backup and Restore dialogs of an advanced PostgreSQL connection: one database, one file,
//! and the options of `pg_dump` or `pg_restore`. State only; `ui/db/utility.rs` draws it.
//!
//! The options are `kubiq_db::pg::dump`'s own structures, so the preview is the argument list the
//! host builds. The preview is built for the connection as it is saved and the server's version.
//! The host builds the list again for the tool it finds, the tool's version and an SSH tunnel's
//! port, and the Jobs panel shows what ran. A restore's preview takes a `.sql` file for a plain
//! SQL script. The host reads the file itself to choose `pg_restore` or `psql`.

use gpui::Entity;
use gpui_component::input::InputState;

use kubiq_db::pg::dump::{self, DumpOptions, Endpoint, RestoreOptions};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::{DbConnection, PasswordState, SslMode};
use kubiq_proto::ids::DbConnId;

/// Which dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UtilityKind {
    Backup,
    Restore,
}

/// The most parallel jobs the dialog offers.
pub const MAX_JOBS: u32 = 16;

/// The dialog, while it is up.
pub struct UtilityDialog {
    pub conn: DbConnId,
    /// The database backed up, or restored into.
    pub database: String,
    pub kind: UtilityKind,
    pub dump: DumpOptions,
    pub restore: RestoreOptions,
    /// The server's version, read from the connection state; [`PgVersion::MIN`] when unknown.
    pub version: PgVersion,
    /// Where the tool connects, as the connection is saved.
    pub endpoint: Endpoint,
    /// Whether a password goes on the tool's environment: the preview shows it masked.
    pub password: bool,
    /// Run was pressed on a restore: the confirm that names the database is up.
    pub confirming: bool,
    /// The file. Made in `build_db_utility_widgets`, where there is a `Window`.
    pub file: Option<Entity<InputState>>,
    /// Schema patterns, comma-separated.
    pub schemas: Option<Entity<InputState>>,
    /// Table patterns, comma-separated.
    pub tables: Option<Entity<InputState>>,
    /// Table patterns left out, comma-separated. A backup's only.
    pub exclude_tables: Option<Entity<InputState>>,
    /// What redraws the preview as a field changes. Goes with the dialog.
    pub watch: Vec<gpui::Subscription>,
}

/// The text of the four fields.
#[derive(Clone, Debug, Default)]
pub struct Fields {
    pub file: String,
    pub schemas: String,
    pub tables: String,
    pub exclude_tables: String,
}

/// `a, b ,, c` is `[a, b, c]`.
fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl UtilityDialog {
    pub fn new(
        conn: &DbConnection,
        database: String,
        kind: UtilityKind,
        version: Option<PgVersion>,
    ) -> Self {
        let config = &conn.config;
        let endpoint = Endpoint {
            host: config.effective_host().to_string(),
            port: config.effective_port().unwrap_or(5432),
            user: config.user.clone(),
            database: database.clone(),
            sslmode: match config.ssl {
                SslMode::Disable => Some("disable"),
                SslMode::Prefer => None,
                SslMode::Require => Some("require"),
                SslMode::VerifyFull => Some("verify-full"),
            },
        };
        Self {
            conn: conn.id,
            database,
            kind,
            dump: DumpOptions::default(),
            restore: RestoreOptions::default(),
            version: version.unwrap_or(PgVersion::MIN),
            endpoint,
            password: conn.password != PasswordState::None,
            confirming: false,
            file: None,
            schemas: None,
            tables: None,
            exclude_tables: None,
            watch: Vec::new(),
        }
    }

    /// Whether the server has what `gate` introduced: the dialog shows only what it has.
    pub fn has(&self, gate: PgVersion) -> bool {
        self.version.has(gate)
    }

    /// The file a new backup proposes: `backups/<database><extension>`, in the project.
    pub fn default_file(&self) -> String {
        match self.kind {
            UtilityKind::Backup => format!("backups/{}{}", self.database, self.dump.format.extension()),
            UtilityKind::Restore => String::new(),
        }
    }

    /// Whether a restore's file is a plain SQL script, as its name says.
    pub fn plain(file: &str) -> bool {
        file.trim().to_ascii_lowercase().ends_with(".sql")
    }

    /// The backup's options, the fields read in.
    pub fn dump_options(&self, f: &Fields) -> DumpOptions {
        DumpOptions {
            schemas: list(&f.schemas),
            tables: list(&f.tables),
            exclude_tables: list(&f.exclude_tables),
            ..self.dump.clone()
        }
    }

    /// The restore's options, the fields read in.
    pub fn restore_options(&self, f: &Fields) -> RestoreOptions {
        RestoreOptions {
            schemas: list(&f.schemas),
            tables: list(&f.tables),
            ..self.restore.clone()
        }
    }

    /// The command line, password masked, or why it cannot run.
    pub fn command(&self, f: &Fields) -> Result<String, String> {
        let v = self.version;
        let file = f.file.trim();
        let (program, args) = match self.kind {
            UtilityKind::Backup => (
                "pg_dump",
                dump::dump_args(&self.dump_options(f), &self.endpoint, file, v, v)?,
            ),
            UtilityKind::Restore if Self::plain(file) => (
                "psql",
                dump::psql_args(
                    &self.restore_options(f),
                    &self.endpoint,
                    file,
                    "KEY",
                    PgVersion::major(99),
                )?,
            ),
            UtilityKind::Restore => (
                "pg_restore",
                dump::restore_args(&self.restore_options(f), &self.endpoint, file, v, v)?,
            ),
        };
        Ok(dump::command_line(program, &args, self.password))
    }

    /// One more or one fewer parallel job; below 1 is the tool's default.
    pub fn step_jobs(jobs: &mut Option<u32>, up: bool) {
        *jobs = match (*jobs, up) {
            (None, true) => Some(2),
            (Some(n), true) => Some((n + 1).min(MAX_JOBS)),
            (Some(n), false) if n > 2 => Some(n - 1),
            _ => None,
        };
    }

    /// One more or one less compression; below 0 is the format's default.
    pub fn step_compression(&mut self, up: bool) {
        self.dump.compression = match (self.dump.compression, up) {
            (None, true) => Some(0),
            (Some(n), true) => Some((n + 1).min(9)),
            (Some(0), false) | (None, false) => None,
            (Some(n), false) => Some(n - 1),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::pg::dump::DumpFormat;
    use kubiq_proto::db::{ConnectionConfig, DbAgentSettings, DbKind};

    fn connection() -> DbConnection {
        let mut config = ConnectionConfig::new(DbKind::Postgres);
        config.host = Some("db.local".into());
        config.user = Some("app".into());
        DbConnection {
            id: DbConnId::generate(),
            config,
            password: PasswordState::Saved,
            agent: DbAgentSettings::default(),
            ssh: None,
            advanced: true,
        }
    }

    #[test]
    fn a_backup_previews_its_command_with_the_password_masked() {
        let mut d = UtilityDialog::new(&connection(), "shop".into(), UtilityKind::Backup, Some(PgVersion(160_002)));
        assert_eq!(d.default_file(), "backups/shop.dump");
        d.dump.format = DumpFormat::Plain;
        assert_eq!(d.default_file(), "backups/shop.sql");
        let f = Fields {
            file: "backups/shop.sql".into(),
            schemas: "sales, , ops".into(),
            ..Fields::default()
        };
        let line = d.command(&f).unwrap();
        assert!(line.starts_with("PGPASSWORD=•••• pg_dump --file backups/shop.sql --format=p"), "{line}");
        assert!(line.contains("--schema sales --schema ops"), "{line}");
        assert!(line.ends_with("--dbname 'dbname='\\''shop'\\'''"), "{line}");
        d.dump.jobs = Some(2);
        assert!(d.command(&f).is_err(), "jobs need the directory format");
    }

    #[test]
    fn a_restore_previews_psql_for_a_sql_file() {
        let d = UtilityDialog::new(&connection(), "shop".into(), UtilityKind::Restore, None);
        let archive = d
            .command(&Fields {
                file: "b/shop.dump".into(),
                ..Fields::default()
            })
            .unwrap();
        assert!(archive.contains("pg_restore") && archive.ends_with("b/shop.dump"));
        let plain = d
            .command(&Fields {
                file: "b/shop.SQL".into(),
                ..Fields::default()
            })
            .unwrap();
        assert!(plain.contains("psql -X --command '\\restrict KEY'"), "{plain}");
        assert!(d.command(&Fields::default()).is_err(), "a restore needs a file");
    }

    #[test]
    fn the_steppers_stop_at_their_ends() {
        let mut jobs = None;
        UtilityDialog::step_jobs(&mut jobs, true);
        assert_eq!(jobs, Some(2));
        UtilityDialog::step_jobs(&mut jobs, false);
        assert_eq!(jobs, None);
        let mut d = UtilityDialog::new(&connection(), "shop".into(), UtilityKind::Backup, None);
        d.step_compression(false);
        assert_eq!(d.dump.compression, None);
        for _ in 0..12 {
            d.step_compression(true);
        }
        assert_eq!(d.dump.compression, Some(9));
    }
}
