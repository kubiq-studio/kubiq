//! The Backup and Restore dialogs of an advanced PostgreSQL connection: one database, one file,
//! and the options of `pg_dump` or `pg_restore`. State only; `ui/db/utility.rs` draws it.
//!
//! The options are `kubiq_db::pg::dump`'s own structures, so the preview is the argument list the
//! host builds. The preview is built for the connection as it is saved, the server's version and
//! the tools the host found (`DbUtilityTools`): each tool's real path, and every gate at the lower
//! of the tool's and the server's version. Until the host answers, the preview names the tool and
//! gates on the server's version. The host builds the list again for an SSH tunnel's port, and
//! the Jobs panel shows what ran. A restore's preview takes a `.sql` file for a plain SQL script
//! ([`dump::by_name`]). The host reads the file and refuses one whose bytes say otherwise, so the
//! tool the preview shows is the tool that runs.
//!
//! A restore reads its file on request (`DbRestoreFile`): an archive's entries, each with a check
//! box ([`UtilityDialog::toc`]), or a script's text, which *Open in SQL tab* opens when the found
//! `psql` has no `\restrict`.

use std::collections::BTreeSet;

use gpui::Entity;
use gpui_component::input::InputState;

use kubiq_db::pg::dump::{
    self, Archive, DumpOptions, Endpoint, FoundTool, RestoreOptions, TocEntry, Tool,
};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::{DbConnection, PasswordState};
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
    /// Functions, triggers and indexes, semicolon-separated (a function's arguments hold
    /// commas). A restore's only.
    pub functions: Option<Entity<InputState>>,
    pub triggers: Option<Entity<InputState>>,
    pub indexes: Option<Entity<InputState>>,
    /// With Create database: the database the archive makes. The job names it, so a database
    /// that is gone can be made again from any database row.
    pub create_name: Option<Entity<InputState>>,
    /// What redraws the preview as a field changes. Goes with the dialog.
    pub watch: Vec<gpui::Subscription>,
    /// The tools the host found for this server; empty until it answers.
    pub tools: Vec<FoundTool>,
    /// The archive's entries, read for the file [`Self::listed`] names.
    pub toc: Vec<TocEntry>,
    /// The file `toc` was read from. A selection applies only while the file field says it.
    pub listed: Option<String>,
    /// The entries left out of the restore.
    pub unticked: BTreeSet<u32>,
    /// A `DbRestoreFile` is in flight. `open_script`: its script opens in a SQL tab.
    pub reading: bool,
    pub open_script: bool,
    /// Why the last read failed.
    pub read_error: Option<String>,
    /// The database the listed archive makes, not yet put in [`Self::create_name`].
    pub archive_database: Option<String>,
}

/// The text of the dialog's fields.
#[derive(Clone, Debug, Default)]
pub struct Fields {
    pub file: String,
    pub schemas: String,
    pub tables: String,
    pub exclude_tables: String,
    pub functions: String,
    pub triggers: String,
    pub indexes: String,
    pub create_name: String,
}

/// `a, b ,, c` is `[a, b, c]`.
fn list(text: &str) -> Vec<String> {
    split(text, ',')
}

/// `text` split at `sep`, each part trimmed, the empty ones left out.
fn split(text: &str, sep: char) -> Vec<String> {
    text.split(sep)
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
        let endpoint = Endpoint::of(&conn.config, &database);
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
            functions: None,
            triggers: None,
            indexes: None,
            create_name: None,
            watch: Vec::new(),
            tools: Vec::new(),
            toc: Vec::new(),
            listed: None,
            unticked: BTreeSet::new(),
            reading: false,
            open_script: false,
            read_error: None,
            archive_database: None,
        }
    }

    /// The tool the host found, if it answered and found one.
    pub fn found(&self, tool: Tool) -> Option<&FoundTool> {
        self.tools.iter().find(|t| t.tool == tool)
    }

    /// The tool's version, or the server's while the host has not said.
    fn client(&self, tool: Tool) -> PgVersion {
        self.found(tool).map_or(self.version, |t| t.version)
    }

    /// The program the preview names: the found path, else the tool's name.
    fn program(&self, tool: Tool) -> String {
        self.found(tool)
            .map_or_else(|| tool.name().to_string(), |t| t.path.clone())
    }

    /// The dialog's own tool: `pg_dump`, or `pg_restore` for a restore.
    fn tool(&self) -> Tool {
        match self.kind {
            UtilityKind::Backup => Tool::PgDump,
            UtilityKind::Restore => Tool::PgRestore,
        }
    }

    /// Whether the server and the dialog's tool both have what `gate` introduced: the dialog
    /// shows only what both have.
    pub fn has(&self, gate: PgVersion) -> bool {
        dump::effective(self.client(self.tool()), self.version).has(gate)
    }

    /// Whether the statistics choice applies: a backup needs `pg_dump` 18 only (it reads an older
    /// server's statistics too), a restore needs 18 on both sides.
    pub fn has_statistics(&self) -> bool {
        match self.kind {
            UtilityKind::Backup => self.client(Tool::PgDump).has(dump::STATISTICS),
            UtilityKind::Restore => self.has(dump::STATISTICS),
        }
    }

    /// Whether the found `psql` has no `\restrict`, so a plain SQL file is refused and can only
    /// be opened in a SQL tab.
    pub fn psql_refuses(&self) -> bool {
        self.found(Tool::Psql)
            .is_some_and(|t| !dump::psql_restricts(t.version))
    }

    /// The selection of entries for `file`: `None` when the file's entries are not listed, or
    /// every entry is ticked. `Some(empty)` when none is.
    pub fn selection(&self, file: &str) -> Option<Vec<u32>> {
        if self.listed.as_deref() != Some(file.trim()) || self.unticked.is_empty() {
            return None;
        }
        Some(
            self.toc
                .iter()
                .map(|e| e.id)
                .filter(|id| !self.unticked.contains(id))
                .collect(),
        )
    }

    /// Tick or untick one entry.
    pub fn toggle_entry(&mut self, id: u32) {
        if !self.unticked.remove(&id) {
            self.unticked.insert(id);
        }
    }

    /// The file a new backup proposes: `backups/<database><extension>`, in the project.
    pub fn default_file(&self) -> String {
        match self.kind {
            UtilityKind::Backup => {
                format!("backups/{}{}", self.database, self.dump.format.extension())
            }
            UtilityKind::Restore => String::new(),
        }
    }

    /// Whether a restore's file is a plain SQL script, as its name says ([`dump::by_name`]).
    pub fn plain(file: &str) -> bool {
        dump::by_name(file) == Archive::PlainSql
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
            functions: split(&f.functions, ';'),
            triggers: split(&f.triggers, ';'),
            indexes: split(&f.indexes, ';'),
            toc: self.selection(&f.file).unwrap_or_default(),
            ..self.restore.clone()
        }
    }

    /// The database the job names: with Create database on a restore of an archive, the name
    /// typed in its field (the database the archive makes), else the dialog's.
    pub fn target(&self, f: &Fields) -> String {
        let create =
            self.kind == UtilityKind::Restore && self.restore.create && !Self::plain(&f.file);
        match f.create_name.trim() {
            name if create && !name.is_empty() => name.to_string(),
            _ => self.database.clone(),
        }
    }

    /// The command line, password masked, or why it cannot run.
    pub fn command(&self, f: &Fields) -> Result<String, String> {
        let server = self.version;
        let file = f.file.trim();
        let endpoint = Endpoint {
            database: self.target(f),
            ..self.endpoint.clone()
        };
        let (tool, args) = match self.kind {
            UtilityKind::Backup => (
                Tool::PgDump,
                dump::dump_args(
                    &self.dump_options(f),
                    &endpoint,
                    file,
                    self.client(Tool::PgDump),
                    server,
                )?,
            ),
            UtilityKind::Restore if Self::plain(file) => (
                Tool::Psql,
                dump::psql_args(
                    &self.restore_options(f),
                    &endpoint,
                    file,
                    "KEY",
                    // Until the host says, the psql is taken to have `\restrict`.
                    self.found(Tool::Psql)
                        .map_or(PgVersion::major(99), |t| t.version),
                )?,
            ),
            UtilityKind::Restore => {
                if self.selection(file).is_some_and(|ids| ids.is_empty()) {
                    return Err("tick at least one entry of the archive".to_string());
                }
                let options = self.restore_options(f);
                let list = (!options.toc.is_empty()).then_some("entries.list");
                (
                    Tool::PgRestore,
                    dump::restore_args_listed(
                        &options,
                        &endpoint,
                        file,
                        list,
                        self.client(Tool::PgRestore),
                        server,
                    )?,
                )
            }
        };
        Ok(dump::command_line(
            &self.program(tool),
            &args,
            self.password,
        ))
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
        let mut d = UtilityDialog::new(
            &connection(),
            "shop".into(),
            UtilityKind::Backup,
            Some(PgVersion(160_002)),
        );
        assert_eq!(d.default_file(), "backups/shop.dump");
        d.dump.format = DumpFormat::Plain;
        assert_eq!(d.default_file(), "backups/shop.sql");
        let f = Fields {
            file: "backups/shop.sql".into(),
            schemas: "sales, , ops".into(),
            ..Fields::default()
        };
        let line = d.command(&f).unwrap();
        assert!(
            line.starts_with("PGPASSWORD=•••• pg_dump --file backups/shop.sql --format=p"),
            "{line}"
        );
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
        assert!(
            plain.contains("psql -X --command '\\restrict KEY'"),
            "{plain}"
        );
        assert!(
            d.command(&Fields::default()).is_err(),
            "a restore needs a file"
        );
    }

    #[test]
    fn the_found_tools_name_the_program_and_gate_the_options() {
        let mut d = UtilityDialog::new(
            &connection(),
            "shop".into(),
            UtilityKind::Backup,
            Some(PgVersion(160_002)),
        );
        let f = Fields {
            file: "b/shop.dump".into(),
            ..Fields::default()
        };
        assert!(d.has(kubiq_db::pg::dump::NO_COMMENTS));
        d.tools = vec![FoundTool {
            tool: Tool::PgDump,
            path: "/opt/pg/10/bin/pg_dump".into(),
            version: PgVersion(100_023),
        }];
        // A pg_dump older than the server is refused, with the version it needs.
        assert!(d.command(&f).unwrap_err().contains("install pg_dump 16"));
        assert!(!d.has(kubiq_db::pg::dump::NO_COMMENTS));
        d.tools[0].version = PgVersion(170_002);
        d.tools[0].path = "/opt/pg/17/bin/pg_dump".into();
        assert!(
            d.command(&f)
                .unwrap()
                .contains("/opt/pg/17/bin/pg_dump --file")
        );
        let r = UtilityDialog {
            tools: vec![FoundTool {
                tool: Tool::Psql,
                path: "psql".into(),
                version: PgVersion(150_002),
            }],
            ..UtilityDialog::new(&connection(), "shop".into(), UtilityKind::Restore, None)
        };
        assert!(r.psql_refuses());
        let plain = Fields {
            file: "b/shop.sql".into(),
            ..Fields::default()
        };
        assert!(r.command(&plain).unwrap_err().contains("no \\restrict"));
    }

    #[test]
    fn a_restore_selects_entries_and_names_the_database_it_creates() {
        let mut d = UtilityDialog::new(
            &connection(),
            "postgres".into(),
            UtilityKind::Restore,
            Some(PgVersion(160_002)),
        );
        d.toc = vec![
            TocEntry {
                id: 7,
                text: "TABLE public a app".into(),
            },
            TocEntry {
                id: 9,
                text: "TABLE public b app".into(),
            },
        ];
        d.listed = Some("b/shop.dump".into());
        let f = Fields {
            file: "b/shop.dump".into(),
            create_name: "shop".into(),
            functions: "add(integer, integer); sub(int)".into(),
            ..Fields::default()
        };
        assert_eq!(d.selection(&f.file), None, "every entry ticked: no list");
        d.toggle_entry(9);
        assert_eq!(d.selection(&f.file), Some(vec![7]));
        assert_eq!(
            d.selection("b/other.dump"),
            None,
            "a selection is for its own file"
        );
        let line = d.command(&f).unwrap();
        assert!(line.contains("--use-list=entries.list"), "{line}");
        assert!(
            line.contains("--function 'add(integer, integer)' --function 'sub(int)'"),
            "{line}"
        );
        d.toggle_entry(7);
        assert!(d.command(&f).is_err(), "no entry ticked");
        assert_eq!(d.target(&f), "postgres", "Create database is off");
        d.restore.create = true;
        assert_eq!(d.target(&f), "shop");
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
