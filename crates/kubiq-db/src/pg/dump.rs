//! Backup and restore of one database: the argument lists of `pg_dump`, `pg_restore` and `psql`,
//! built from option structures.
//!
//! **Pure.** The host finds the tools, reads their versions and runs them. Here are only the
//! argument lists, the version gates and the text a dialog shows.
//!
//! - **Gates.** A flag the found tool does not know fails the job, and a flag the server lacks
//!   fails it too. So every gate is checked against the lower of the client and server versions
//!   ([`effective`]). A refused option names itself and the release it needs.
//! - **No password on the command line.** The host passes it in `PGPASSWORD`, on the child's
//!   environment only. [`command_line`] shows it masked.
//! - **The database name goes in a conninfo string** (`--dbname "dbname='x'"`), so a name with `=`
//!   cannot add options ([`conninfo`]).
//! - **A plain SQL restore runs through `psql` only if it supports `\restrict`** ([`psql_restricts`]).
//!   The host sends `\restrict <random key>` before the file, so a `\!` line in the file cannot run
//!   a shell command. The options of `pg_restore` do not apply to a script, so `psql_args`
//!   refuses them.
//! - **A plain SQL file stays in its database.** [`PlainScan`] reads the file before the run. A
//!   file that makes, drops or alters a database, or that connects to another one, is refused.
//!   [`script_error`] counts every `error:` line of `psql`, except those of the file's own
//!   `\restrict` and `\unrestrict` lines.
//! - **`pg_restore --create` connects through another database** ([`create_through`]). It makes
//!   the database the archive names, which the host first reads ([`archive_dbname`]) and compares
//!   with the job's database.
//! - **A selection of archive entries** goes as a `--use-list` file ([`toc_list`]) of the dump ids
//!   that [`parse_toc`] read from `pg_restore --list`. The host writes the file.
//! - **The PostgreSQL 18 statistics flags** ([`Statistics`]): a restore gates them like every
//!   other flag. A dump gates them on the client only, because `pg_dump` 18 reads an older
//!   server's statistics. `--statistics` with schema only or data only is refused first.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::version::{PgVersion, too_old};
use crate::conn::{ConnectionConfig, SslMode};

/// `pg_dump --jobs`.
pub const DUMP_JOBS: PgVersion = PgVersion(90300);
/// `--if-exists`.
pub const IF_EXISTS: PgVersion = PgVersion(90400);
/// `--no-comments`.
pub const NO_COMMENTS: PgVersion = PgVersion::major(11);
/// `--rows-per-insert`.
pub const ROWS_PER_INSERT: PgVersion = PgVersion::major(12);
/// `--on-conflict-do-nothing`.
pub const ON_CONFLICT_DO_NOTHING: PgVersion = PgVersion::major(12);
/// `--large-objects` in place of `--blobs`.
pub const LARGE_OBJECTS: PgVersion = PgVersion::major(16);
/// `--statistics`, `--no-statistics` and `--statistics-only`.
pub const STATISTICS: PgVersion = PgVersion::major(18);

/// The optimizer statistics, PostgreSQL 18 and later. `Default` adds no flag: the tool's own
/// default applies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Statistics {
    #[default]
    Default,
    /// `--statistics`.
    With,
    /// `--no-statistics`.
    Without,
    /// `--statistics-only`: no definition and no row.
    Only,
}

impl Statistics {
    pub const ALL: [Statistics; 4] = [
        Statistics::Default,
        Statistics::With,
        Statistics::Without,
        Statistics::Only,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Statistics::Default => "Tool default",
            Statistics::With => "With statistics",
            Statistics::Without => "No statistics",
            Statistics::Only => "Statistics only",
        }
    }

    fn flag(self) -> Option<&'static str> {
        match self {
            Statistics::Default => None,
            Statistics::With => Some("--statistics"),
            Statistics::Without => Some("--no-statistics"),
            Statistics::Only => Some("--statistics-only"),
        }
    }
}

/// The statistics flag, checked: PostgreSQL 18 at `at`, `--statistics-only` with no other content
/// choice, and `--statistics` with neither schema only nor data only (the tools refuse both
/// pairs). A dump passes its client's version: `pg_dump` 18 reads the statistics of an older
/// server too. A restore passes the effective version: the server writes them.
fn statistics_args(
    stats: Statistics,
    content: DumpContent,
    sections: &[Section],
    at: PgVersion,
    args: &mut Vec<String>,
) -> Result<(), String> {
    let Some(flag) = stats.flag() else {
        return Ok(());
    };
    gate(true, flag, STATISTICS, at)?;
    if stats == Statistics::Only && (content != DumpContent::All || !sections.is_empty()) {
        return Err(
            "--statistics-only cannot go with sections, schema only or data only".to_string(),
        );
    }
    if stats == Statistics::With && content != DumpContent::All {
        return Err("--statistics cannot go with schema only or data only".to_string());
    }
    args.push(flag.to_string());
    Ok(())
}

/// The three tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    PgDump,
    PgRestore,
    Psql,
}

impl Tool {
    /// The executable's name, without an extension.
    pub fn name(self) -> &'static str {
        match self {
            Tool::PgDump => "pg_dump",
            Tool::PgRestore => "pg_restore",
            Tool::Psql => "psql",
        }
    }
}

/// `pg_dump --format`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DumpFormat {
    /// One compressed archive file. `pg_restore` reads it.
    #[default]
    Custom,
    /// A folder with one file per table. The only format `--jobs` works with.
    Directory,
    Tar,
    /// A SQL script. `psql` runs it.
    Plain,
}

impl DumpFormat {
    pub const ALL: [DumpFormat; 4] = [
        DumpFormat::Custom,
        DumpFormat::Directory,
        DumpFormat::Tar,
        DumpFormat::Plain,
    ];

    fn flag(self) -> &'static str {
        match self {
            DumpFormat::Custom => "c",
            DumpFormat::Directory => "d",
            DumpFormat::Tar => "t",
            DumpFormat::Plain => "p",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DumpFormat::Custom => "Custom",
            DumpFormat::Directory => "Directory",
            DumpFormat::Tar => "Tar",
            DumpFormat::Plain => "Plain SQL",
        }
    }

    /// The file name ending a new backup gets: empty for a folder.
    pub fn extension(self) -> &'static str {
        match self {
            DumpFormat::Custom => ".dump",
            DumpFormat::Directory => "",
            DumpFormat::Tar => ".tar",
            DumpFormat::Plain => ".sql",
        }
    }
}

/// What part of the database: all of it, the definitions, or the rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DumpContent {
    #[default]
    All,
    SchemaOnly,
    DataOnly,
}

impl DumpContent {
    pub const ALL: [DumpContent; 3] = [
        DumpContent::All,
        DumpContent::SchemaOnly,
        DumpContent::DataOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DumpContent::All => "Schema and data",
            DumpContent::SchemaOnly => "Schema only",
            DumpContent::DataOnly => "Data only",
        }
    }

    fn flag(self) -> Option<&'static str> {
        match self {
            DumpContent::All => None,
            DumpContent::SchemaOnly => Some("--schema-only"),
            DumpContent::DataOnly => Some("--data-only"),
        }
    }
}

/// `--section`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    PreData,
    Data,
    PostData,
}

impl Section {
    fn name(self) -> &'static str {
        match self {
            Section::PreData => "pre-data",
            Section::Data => "data",
            Section::PostData => "post-data",
        }
    }
}

/// `pg_dump`'s options. The name lists are patterns, as `pg_dump` reads them (`"MyTable"`,
/// `sales.*`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct DumpOptions {
    pub format: DumpFormat,
    pub content: DumpContent,
    /// Empty: every section. Not with `content` other than `All`.
    pub sections: Vec<Section>,
    pub schemas: Vec<String>,
    pub exclude_schemas: Vec<String>,
    pub tables: Vec<String>,
    pub exclude_tables: Vec<String>,
    pub no_owner: bool,
    pub no_privileges: bool,
    pub clean: bool,
    /// With `clean` only.
    pub if_exists: bool,
    pub create: bool,
    pub no_comments: bool,
    /// Large objects too, even with a schema or table list.
    pub large_objects: bool,
    pub inserts: bool,
    pub column_inserts: bool,
    pub rows_per_insert: Option<u32>,
    /// With one of the three insert options only.
    pub on_conflict_do_nothing: bool,
    pub encoding: Option<String>,
    /// Parallel workers. The directory format only.
    pub jobs: Option<u32>,
    /// `0` to `9`. Not for the tar format.
    pub compression: Option<u32>,
    /// PostgreSQL 18 and later.
    pub statistics: Statistics,
}

/// `pg_restore`'s options, and the two a plain SQL restore through `psql` takes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct RestoreOptions {
    pub content: DumpContent,
    pub sections: Vec<Section>,
    pub schemas: Vec<String>,
    pub exclude_schemas: Vec<String>,
    pub tables: Vec<String>,
    pub no_owner: bool,
    pub no_privileges: bool,
    /// Drop each object before it is made again.
    pub clean: bool,
    /// With `clean` only.
    pub if_exists: bool,
    /// Make the database the archive names, connected through the target database.
    pub create: bool,
    /// One transaction: all or nothing. Also for a plain SQL file.
    pub single_transaction: bool,
    /// Stop at the first error. Not for a plain SQL file.
    pub exit_on_error: bool,
    pub no_data_for_failed_tables: bool,
    pub no_comments: bool,
    pub jobs: Option<u32>,
    /// `--function`: each a function's name with its arguments, `add(integer, integer)`.
    pub functions: Vec<String>,
    /// `--trigger`.
    pub triggers: Vec<String>,
    /// `--index`.
    pub indexes: Vec<String>,
    /// The archive's entries to restore, by dump id ([`parse_toc`]). Empty: every entry. The
    /// host writes them to a list file and passes it as `--use-list`.
    pub toc: Vec<u32>,
    /// PostgreSQL 18 and later.
    pub statistics: Statistics,
}

/// One entry of an archive's table of contents, as `pg_restore --list` prints it:
/// `215; 1259 16386 TABLE public orders app`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TocEntry {
    /// The dump id, the number a list file names.
    pub id: u32,
    /// The rest of the line after the two object ids: the kind, the schema, the name and the
    /// owner, as the tool prints them.
    pub text: String,
}

/// The entries of `pg_restore --list`. A comment line (`;`) or a line that does not start with
/// a dump id is left out.
pub fn parse_toc(listing: &str) -> Vec<TocEntry> {
    listing
        .lines()
        .filter_map(|line| {
            let (id, rest) = line.split_once(';')?;
            let id = id.trim().parse::<u32>().ok().filter(|id| *id > 0)?;
            // `<tableoid> <oid> <the rest>`
            let mut words = rest.trim_start().splitn(3, ' ');
            let (_, _, text) = (words.next()?, words.next()?, words.next()?);
            Some(TocEntry {
                id,
                text: text.trim().to_string(),
            })
        })
        .collect()
}

/// The text of a `--use-list` file that restores the entries `ids`, one dump id a line.
pub fn toc_list(ids: &[u32]) -> String {
    ids.iter().map(|id| format!("{id}\n")).collect()
}

/// What the host read from a restore file for the window's dialog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreFile {
    /// An archive: the database `--create` makes, and its entries ([`parse_toc`]).
    Archive {
        database: Option<String>,
        toc: Vec<TocEntry>,
    },
    /// A plain SQL file's text, to open in a SQL tab.
    Script(String),
}

/// The largest SQL file the window may open in a SQL tab, in bytes.
pub const SCRIPT_MAX: u64 = 8 * 1024 * 1024;

/// A tool the host found, and the version it printed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundTool {
    pub tool: Tool,
    /// The executable's full path on the host's machine.
    pub path: String,
    pub version: PgVersion,
}

/// Where a tool connects. The host fills it from the dialled connection, after an SSH tunnel took
/// its place. It never holds the password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub database: String,
    /// libpq's `sslmode`; `None` is libpq's default.
    pub sslmode: Option<&'static str>,
    /// The connection's other libpq keys the tools take ([`TOOL_PARAMS`]), in the conninfo.
    pub params: Vec<(&'static str, String)>,
}

/// The connection parameters a tool takes from the saved connection. `application_name` is not
/// one: the host names the job's sessions itself (`PGAPPNAME`).
pub const TOOL_PARAMS: [&str; 4] = ["sslrootcert", "sslcert", "sslkey", "connect_timeout"];

impl Endpoint {
    /// Where a tool connects for `config`: its host and port (an SSH tunnel's, if the config is
    /// the dialled one), user, `sslmode` and [`TOOL_PARAMS`].
    pub fn of(config: &ConnectionConfig, database: &str) -> Self {
        Self {
            host: config.effective_host().to_string(),
            port: config.effective_port().unwrap_or(5432),
            user: config.user.clone(),
            database: database.to_string(),
            sslmode: match config.ssl {
                SslMode::Disable => Some("disable"),
                SslMode::Prefer => None,
                SslMode::Require => Some("require"),
                SslMode::VerifyFull => Some("verify-full"),
            },
            params: tool_params(&config.params),
        }
    }
}

fn tool_params(params: &BTreeMap<String, String>) -> Vec<(&'static str, String)> {
    TOOL_PARAMS
        .iter()
        .filter_map(|key| {
            let value = params
                .get(*key)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())?;
            Some((*key, value.to_string()))
        })
        .collect()
}

/// The database `pg_restore --create` connects through. It drops and makes the target, so it
/// cannot be connected to the target.
pub fn create_through(database: &str) -> &'static str {
    if database == "postgres" {
        "template1"
    } else {
        "postgres"
    }
}

/// The database name in the header of `pg_restore --list`: the line `;     dbname: shop`.
pub fn archive_dbname(listing: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        let rest = line
            .strip_prefix(';')?
            .trim_start()
            .strip_prefix("dbname:")?;
        Some(rest.trim().to_string()).filter(|name| !name.is_empty())
    })
}

/// A plain SQL file, read line by line before a restore.
#[derive(Clone, Debug, Default)]
pub struct PlainScan {
    /// The first line that leaves the target database: a `CREATE`, `DROP` or `ALTER DATABASE`, or
    /// a `\connect`. The words may be on two lines.
    pub leaves: Option<(u64, String)>,
    /// The numbers of the file's own `\restrict` and `\unrestrict` lines. Under the host's key
    /// they fail, and [`script_error`] excuses them.
    pub restrict_lines: Vec<u64>,
    /// The last word of the lines read, for a statement split over two lines.
    last_word: String,
}

impl PlainScan {
    /// Read line `n` (from 1).
    pub fn line(&mut self, n: u64, line: &str) {
        let trimmed = line.trim_start();
        if trimmed.starts_with("\\restrict") || trimmed.starts_with("\\unrestrict") {
            self.restrict_lines.push(n);
            return;
        }
        if self.leaves.is_some() {
            return;
        }
        let meta = trimmed.split_whitespace().next().unwrap_or("");
        if meta == "\\c" || meta == "\\connect" {
            self.leaves = Some((n, line.trim().to_string()));
            return;
        }
        let words = trimmed
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty());
        for word in words {
            let word = word.to_ascii_lowercase();
            if word == "database" && matches!(self.last_word.as_str(), "create" | "drop" | "alter")
            {
                self.leaves = Some((n, line.trim().to_string()));
                return;
            }
            self.last_word = word;
        }
    }

    /// Why the file is refused, if it is.
    pub fn refusal(&self) -> Option<String> {
        let (n, line) = self.leaves.as_ref()?;
        let line: String = line.chars().take(80).collect();
        Some(format!(
            "line {n} of the file acts on a database other than the target ({line}); open the file \
             in a SQL tab, read it, and run it there"
        ))
    }
}

/// Whether a `psql` output line reports a failure: any `error:`, in any case. A line of the file's
/// own `\restrict` or `\unrestrict` (`psql:<file>:<n>: error: …`, `n` in `excused`) does not
/// count.
pub fn script_error(line: &str, excused: &[u64]) -> bool {
    let lower = line.to_ascii_lowercase();
    let Some(at) = lower.find("error:") else {
        return false;
    };
    if lower.starts_with("psql:") {
        let head = line[..at].trim_end().trim_end_matches(':');
        if let Some(n) = head
            .rsplit(':')
            .next()
            .and_then(|n| n.trim().parse::<u64>().ok())
        {
            return !excused.contains(&n);
        }
    }
    true
}

/// What a restore file holds, from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Archive {
    /// Custom, directory or tar: `pg_restore` reads it.
    Archive,
    /// A SQL script: `psql` runs it.
    PlainSql,
}

/// Bytes enough for [`sniff`].
pub const SNIFF_LEN: usize = 512;

/// What a file holds: a folder is a directory archive, `PGDMP` starts a custom one, `ustar` at 257
/// marks a tar one. Anything else is SQL.
pub fn sniff(head: &[u8], is_dir: bool) -> Archive {
    if is_dir || head.starts_with(b"PGDMP") || head.get(257..262) == Some(b"ustar".as_slice()) {
        Archive::Archive
    } else {
        Archive::PlainSql
    }
}

/// What a restore file holds, as its name says: a name that ends in `.sql` is a SQL script. The
/// dialog's preview takes this. The host refuses a file whose bytes ([`sniff`]) say otherwise, so
/// the tool that runs is the one the preview showed.
pub fn by_name(file: &str) -> Archive {
    if file.trim().to_ascii_lowercase().ends_with(".sql") {
        Archive::PlainSql
    } else {
        Archive::Archive
    }
}

/// The version a tool prints: `pg_dump (PostgreSQL) 16.15 (Ubuntu 16.15-1)` is 16.15.
pub fn tool_version(text: &str) -> Option<PgVersion> {
    text.split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        .and_then(PgVersion::from_server_version)
}

/// The version every gate is checked against: the lower of the tool's and the server's.
pub fn effective(client: PgVersion, server: PgVersion) -> PgVersion {
    client.min(server)
}

/// The major release as one number to compare: 16 is 1600, 9.6 is 906.
fn major_key(v: PgVersion) -> u32 {
    if v.0 >= 100_000 {
        v.0 / 10_000 * 100
    } else {
        v.0 / 100
    }
}

/// `pg_dump` refuses a server newer than itself. Refuse it first, and say which one it needs.
pub fn check_dump_client(client: PgVersion, server: PgVersion) -> Result<(), String> {
    if major_key(client) >= major_key(server) {
        return Ok(());
    }
    Err(format!(
        "pg_dump {} cannot back up a PostgreSQL {} server; install pg_dump {} or later",
        client.label(),
        server.label(),
        server.label()
    ))
}

/// Whether this `psql` has `\restrict`: the first fixed release of each major version, and every
/// major version after 18.
pub fn psql_restricts(client: PgVersion) -> bool {
    let first = match client.0 / 10_000 {
        14 => 140_024,
        15 => 150_019,
        16 => 160_015,
        17 => 170_011,
        18 => 180_006,
        major => return major > 18,
    };
    client.0 >= first
}

/// A libpq conninfo value, quoted: `'it''s'` is written `'it\'s'`.
fn conninfo_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        if c == '\'' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// The `--dbname` value: the database name, and `sslmode`, as a conninfo string.
pub fn conninfo(endpoint: &Endpoint) -> String {
    let mut out = format!("dbname={}", conninfo_value(&endpoint.database));
    if let Some(mode) = endpoint.sslmode {
        out.push_str(&format!(" sslmode={}", conninfo_value(mode)));
    }
    for (key, value) in &endpoint.params {
        out.push_str(&format!(" {key}={}", conninfo_value(value)));
    }
    out
}

/// `--host --port --username --no-password`, then `--dbname`.
fn connection_args(endpoint: &Endpoint, args: &mut Vec<String>) {
    args.extend(["--host".to_string(), endpoint.host.clone()]);
    args.extend(["--port".to_string(), endpoint.port.to_string()]);
    if let Some(user) = endpoint.user.as_ref().filter(|u| !u.is_empty()) {
        args.extend(["--username".to_string(), user.clone()]);
    }
    args.push("--no-password".to_string());
    args.extend(["--dbname".to_string(), conninfo(endpoint)]);
}

fn gate(on: bool, option: &str, gate: PgVersion, at: PgVersion) -> Result<(), String> {
    if on && !at.has(gate) {
        return Err(too_old(option, gate, at));
    }
    Ok(())
}

/// Each name as `--flag name`. An empty name is refused.
fn names(flag: &str, list: &[String], args: &mut Vec<String>) -> Result<(), String> {
    for name in list {
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("{flag} has an empty name"));
        }
        args.extend([flag.to_string(), name.to_string()]);
    }
    Ok(())
}

/// What `content` and `sections` share, checked: one or the other.
fn content_args(
    content: DumpContent,
    sections: &[Section],
    args: &mut Vec<String>,
) -> Result<(), String> {
    if content != DumpContent::All && !sections.is_empty() {
        return Err("choose sections, or schema only or data only, not both".to_string());
    }
    args.extend(content.flag().map(str::to_string));
    for section in sections {
        args.push(format!("--section={}", section.name()));
    }
    Ok(())
}

/// The `pg_dump` arguments that write `file`, after [`check_dump_client`].
pub fn dump_args(
    o: &DumpOptions,
    endpoint: &Endpoint,
    file: &str,
    client: PgVersion,
    server: PgVersion,
) -> Result<Vec<String>, String> {
    check_dump_client(client, server)?;
    let at = effective(client, server);
    if file.trim().is_empty() {
        return Err("the backup needs a file".to_string());
    }
    let mut args = vec![
        "--file".to_string(),
        file.to_string(),
        format!("--format={}", o.format.flag()),
        "--verbose".to_string(),
    ];
    content_args(o.content, &o.sections, &mut args)?;
    statistics_args(o.statistics, o.content, &o.sections, client, &mut args)?;
    if let Some(jobs) = o.jobs {
        if o.format != DumpFormat::Directory {
            return Err("--jobs works only with the directory format".to_string());
        }
        if jobs == 0 {
            return Err("--jobs needs at least 1".to_string());
        }
        gate(true, "--jobs", DUMP_JOBS, at)?;
        args.push(format!("--jobs={jobs}"));
    }
    if let Some(level) = o.compression {
        if o.format == DumpFormat::Tar {
            return Err("the tar format is not compressed".to_string());
        }
        if level > 9 {
            return Err("--compress is 0 to 9".to_string());
        }
        args.push(format!("--compress={level}"));
    }
    if o.clean && o.content == DumpContent::DataOnly {
        return Err("--clean cannot go with data only".to_string());
    }
    if o.if_exists && !o.clean {
        return Err("--if-exists needs --clean".to_string());
    }
    gate(o.if_exists, "--if-exists", IF_EXISTS, at)?;
    gate(o.no_comments, "--no-comments", NO_COMMENTS, at)?;
    gate(
        o.rows_per_insert.is_some(),
        "--rows-per-insert",
        ROWS_PER_INSERT,
        at,
    )?;
    gate(
        o.on_conflict_do_nothing,
        "--on-conflict-do-nothing",
        ON_CONFLICT_DO_NOTHING,
        at,
    )?;
    let inserts = o.inserts || o.column_inserts || o.rows_per_insert.is_some();
    if o.on_conflict_do_nothing && !inserts {
        return Err("--on-conflict-do-nothing needs one of the insert options".to_string());
    }
    for (on, flag) in [
        (o.clean, "--clean"),
        (o.if_exists, "--if-exists"),
        (o.create, "--create"),
        (o.no_owner, "--no-owner"),
        (o.no_privileges, "--no-privileges"),
        (o.no_comments, "--no-comments"),
        (o.inserts, "--inserts"),
        (o.column_inserts, "--column-inserts"),
        (o.on_conflict_do_nothing, "--on-conflict-do-nothing"),
    ] {
        if on {
            args.push(flag.to_string());
        }
    }
    if let Some(rows) = o.rows_per_insert {
        if rows == 0 {
            return Err("--rows-per-insert needs at least 1".to_string());
        }
        args.push(format!("--rows-per-insert={rows}"));
    }
    if o.large_objects {
        let flag = if at.has(LARGE_OBJECTS) {
            "--large-objects"
        } else {
            "--blobs"
        };
        args.push(flag.to_string());
    }
    if let Some(encoding) = o
        .encoding
        .as_ref()
        .map(|e| e.trim())
        .filter(|e| !e.is_empty())
    {
        args.push(format!("--encoding={encoding}"));
    }
    names("--schema", &o.schemas, &mut args)?;
    names("--exclude-schema", &o.exclude_schemas, &mut args)?;
    names("--table", &o.tables, &mut args)?;
    names("--exclude-table", &o.exclude_tables, &mut args)?;
    connection_args(endpoint, &mut args);
    Ok(args)
}

/// The `pg_restore` arguments that read the archive `file` into the endpoint's database. A
/// selection of entries ([`RestoreOptions::toc`]) needs [`restore_args_listed`].
pub fn restore_args(
    o: &RestoreOptions,
    endpoint: &Endpoint,
    file: &str,
    client: PgVersion,
    server: PgVersion,
) -> Result<Vec<String>, String> {
    restore_args_listed(o, endpoint, file, None, client, server)
}

/// [`restore_args`], with `list` the `--use-list` file that holds [`RestoreOptions::toc`]
/// ([`toc_list`]).
pub fn restore_args_listed(
    o: &RestoreOptions,
    endpoint: &Endpoint,
    file: &str,
    list: Option<&str>,
    client: PgVersion,
    server: PgVersion,
) -> Result<Vec<String>, String> {
    let at = effective(client, server);
    if file.trim().is_empty() {
        return Err("the restore needs a file".to_string());
    }
    let mut args = vec!["--verbose".to_string()];
    content_args(o.content, &o.sections, &mut args)?;
    statistics_args(o.statistics, o.content, &o.sections, at, &mut args)?;
    if !o.toc.is_empty() {
        let list = list.ok_or("a selection of entries needs a list file")?;
        args.push(format!("--use-list={list}"));
    }
    if o.clean && o.content == DumpContent::DataOnly {
        return Err("--clean cannot go with data only".to_string());
    }
    if o.if_exists && !o.clean {
        return Err("--if-exists needs --clean".to_string());
    }
    if o.create && o.single_transaction {
        return Err("--create cannot go with --single-transaction".to_string());
    }
    if let Some(jobs) = o.jobs {
        if o.single_transaction {
            return Err("--jobs cannot go with --single-transaction".to_string());
        }
        if jobs == 0 {
            return Err("--jobs needs at least 1".to_string());
        }
        args.push(format!("--jobs={jobs}"));
    }
    gate(o.if_exists, "--if-exists", IF_EXISTS, at)?;
    gate(o.no_comments, "--no-comments", NO_COMMENTS, at)?;
    for (on, flag) in [
        (o.clean, "--clean"),
        (o.if_exists, "--if-exists"),
        (o.create, "--create"),
        (o.no_owner, "--no-owner"),
        (o.no_privileges, "--no-privileges"),
        (o.no_comments, "--no-comments"),
        (o.single_transaction, "--single-transaction"),
        (o.exit_on_error, "--exit-on-error"),
        (o.no_data_for_failed_tables, "--no-data-for-failed-tables"),
    ] {
        if on {
            args.push(flag.to_string());
        }
    }
    names("--schema", &o.schemas, &mut args)?;
    names("--exclude-schema", &o.exclude_schemas, &mut args)?;
    names("--table", &o.tables, &mut args)?;
    names("--function", &o.functions, &mut args)?;
    names("--trigger", &o.triggers, &mut args)?;
    names("--index", &o.indexes, &mut args)?;
    if o.create {
        let through = Endpoint {
            database: create_through(&endpoint.database).to_string(),
            ..endpoint.clone()
        };
        connection_args(&through, &mut args);
    } else {
        connection_args(endpoint, &mut args);
    }
    args.push(file.to_string());
    Ok(args)
}

/// The `psql` arguments that run the SQL script `file` with `\restrict key` sent first, so no
/// backslash command in the file runs. `-X` keeps the user's `.psqlrc` out.
///
/// `psql` goes on after an error: the file's own `\restrict` line fails against the host's key, so
/// `ON_ERROR_STOP` would stop every restore at once. Only `single_transaction` applies. The other
/// options are already written in the script, so each one set is refused by name.
pub fn psql_args(
    o: &RestoreOptions,
    endpoint: &Endpoint,
    file: &str,
    key: &str,
    client: PgVersion,
) -> Result<Vec<String>, String> {
    if !psql_restricts(client) {
        return Err(format!(
            "psql {} has no \\restrict, so the script could run shell commands; open the file in \
             a SQL tab, read it, and run it there",
            client.label()
        ));
    }
    if file.trim().is_empty() {
        return Err("the restore needs a file".to_string());
    }
    if !key.chars().all(|c| c.is_ascii_alphanumeric()) || key.is_empty() {
        return Err("the restrict key is letters and digits".to_string());
    }
    let set: Vec<&str> = [
        (o.content != DumpContent::All, "schema or data only"),
        (!o.sections.is_empty(), "sections"),
        (
            !o.schemas.is_empty() || !o.exclude_schemas.is_empty(),
            "schemas",
        ),
        (!o.tables.is_empty(), "tables"),
        (
            !o.functions.is_empty() || !o.triggers.is_empty() || !o.indexes.is_empty(),
            "functions, triggers or indexes",
        ),
        (!o.toc.is_empty(), "a selection of entries"),
        (o.statistics != Statistics::Default, "statistics"),
        (o.no_owner, "no owner"),
        (o.no_privileges, "no privileges"),
        (o.clean, "clean"),
        (o.if_exists, "if exists"),
        (o.create, "create database"),
        (o.exit_on_error, "stop at the first error"),
        (o.no_data_for_failed_tables, "no data for failed tables"),
        (o.no_comments, "no comments"),
        (o.jobs.is_some(), "parallel jobs"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    if !set.is_empty() {
        return Err(format!(
            "a plain SQL file runs as it is written, so these options do not apply to it: {}",
            set.join(", ")
        ));
    }
    let mut args = vec!["-X".to_string()];
    if o.single_transaction {
        args.push("--single-transaction".to_string());
    }
    args.extend(["--command".to_string(), format!("\\restrict {key}")]);
    args.extend(["--file".to_string(), file.to_string()]);
    connection_args(endpoint, &mut args);
    Ok(args)
}

/// The command line as a dialog and the Jobs panel show it: `PGPASSWORD=••••` first when a
/// password goes on the environment, every argument quoted for a POSIX shell, and the value of a
/// `password=` in any argument masked.
pub fn command_line(program: &str, args: &[String], password: bool) -> String {
    let mut out = Vec::with_capacity(args.len() + 2);
    if password {
        out.push("PGPASSWORD=••••".to_string());
    }
    out.push(shell_quote(program));
    out.extend(args.iter().map(|a| shell_quote(&mask(a))));
    out.join(" ")
}

/// `password=secret` and `password='a b'` become `password=••••`.
fn mask(arg: &str) -> String {
    let Some(at) = arg.find("password=") else {
        return arg.to_string();
    };
    let (head, rest) = arg.split_at(at + "password=".len());
    let end = if rest.starts_with('\'') {
        let mut escaped = false;
        rest.char_indices()
            .skip(1)
            .find(|(_, c)| {
                let close = *c == '\'' && !escaped;
                escaped = *c == '\\' && !escaped;
                close
            })
            .map_or(rest.len(), |(i, _)| i + 1)
    } else {
        rest.find(' ').unwrap_or(rest.len())
    };
    format!("{head}••••{}", mask(&rest[end..]))
}

fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,•".contains(c));
    if safe {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V16: PgVersion = PgVersion(160_015);
    const V11: PgVersion = PgVersion(110_022);

    fn endpoint() -> Endpoint {
        Endpoint {
            host: "127.0.0.1".into(),
            port: 6543,
            user: Some("app".into()),
            database: "shop".into(),
            sslmode: Some("require"),
            params: Vec::new(),
        }
    }

    #[test]
    fn a_tool_version_reads() {
        let read = tool_version;
        assert_eq!(
            read("pg_dump (PostgreSQL) 16.15 (Ubuntu 16.15-0ubuntu0.24.04.1)"),
            Some(V16)
        );
        assert_eq!(
            read("pg_restore (PostgreSQL) 9.6.24"),
            Some(PgVersion(90_624))
        );
        assert_eq!(
            read("psql (PostgreSQL) 17beta1\n"),
            Some(PgVersion(170_000))
        );
        assert_eq!(read("pg_dump: command not found"), None);
    }

    #[test]
    fn an_older_pg_dump_is_refused_with_the_version_it_needs() {
        assert!(check_dump_client(V16, PgVersion(160_002)).is_ok());
        assert!(check_dump_client(V16, PgVersion(90_624)).is_ok());
        assert!(check_dump_client(PgVersion(90_624), PgVersion(90_500)).is_ok());
        assert_eq!(
            check_dump_client(V16, PgVersion(170_000)).unwrap_err(),
            "pg_dump 16 cannot back up a PostgreSQL 17 server; install pg_dump 17 or later"
        );
        assert!(
            dump_args(
                &DumpOptions::default(),
                &endpoint(),
                "f",
                V16,
                PgVersion(170_000)
            )
            .is_err()
        );
    }

    #[test]
    fn a_custom_dump_has_its_arguments_in_order() {
        let o = DumpOptions {
            no_owner: true,
            clean: true,
            if_exists: true,
            schemas: vec!["sales".into()],
            exclude_tables: vec!["sales.audit_*".into()],
            compression: Some(6),
            large_objects: true,
            ..Default::default()
        };
        let args = dump_args(&o, &endpoint(), "/b/shop.dump", V16, V16).unwrap();
        assert_eq!(
            args.join(" "),
            "--file /b/shop.dump --format=c --verbose --compress=6 --clean --if-exists \
             --no-owner --large-objects --schema sales --exclude-table sales.audit_* \
             --host 127.0.0.1 --port 6543 --username app --no-password \
             --dbname dbname='shop' sslmode='require'"
        );
    }

    #[test]
    fn the_gates_take_the_lower_version() {
        let o = DumpOptions {
            rows_per_insert: Some(100),
            ..Default::default()
        };
        assert!(dump_args(&o, &endpoint(), "f", V16, V16).is_ok());
        // A server of 11 under a pg_dump of 16: the server's version gates.
        assert_eq!(
            dump_args(&o, &endpoint(), "f", V16, V11).unwrap_err(),
            "--rows-per-insert needs PostgreSQL 12 or later; the server is 11"
        );
        let blobs = DumpOptions {
            large_objects: true,
            ..Default::default()
        };
        let args = dump_args(&blobs, &endpoint(), "f", V16, V11).unwrap();
        assert!(args.contains(&"--blobs".to_string()));
        let comments = RestoreOptions {
            no_comments: true,
            ..Default::default()
        };
        assert!(restore_args(&comments, &endpoint(), "f", PgVersion(100_000), V16).is_err());
        assert!(restore_args(&comments, &endpoint(), "f", V11, V16).is_ok());
    }

    #[test]
    fn jobs_go_only_with_the_directory_format() {
        let custom = DumpOptions {
            jobs: Some(4),
            ..Default::default()
        };
        assert_eq!(
            dump_args(&custom, &endpoint(), "f", V16, V16).unwrap_err(),
            "--jobs works only with the directory format"
        );
        let dir = DumpOptions {
            format: DumpFormat::Directory,
            ..custom
        };
        assert!(
            dump_args(&dir, &endpoint(), "f", V16, V16)
                .unwrap()
                .contains(&"--jobs=4".to_string())
        );
    }

    #[test]
    fn pairs_the_tools_refuse_are_refused() {
        let bad = [
            DumpOptions {
                if_exists: true,
                ..Default::default()
            },
            DumpOptions {
                clean: true,
                content: DumpContent::DataOnly,
                ..Default::default()
            },
            DumpOptions {
                content: DumpContent::SchemaOnly,
                sections: vec![Section::Data],
                ..Default::default()
            },
            DumpOptions {
                on_conflict_do_nothing: true,
                ..Default::default()
            },
            DumpOptions {
                format: DumpFormat::Tar,
                compression: Some(5),
                ..Default::default()
            },
            DumpOptions {
                tables: vec![" ".into()],
                ..Default::default()
            },
        ];
        for o in bad {
            assert!(dump_args(&o, &endpoint(), "f", V16, V16).is_err(), "{o:?}");
        }
        assert!(dump_args(&DumpOptions::default(), &endpoint(), " ", V16, V16).is_err());
        let restore = [
            RestoreOptions {
                create: true,
                single_transaction: true,
                ..Default::default()
            },
            RestoreOptions {
                jobs: Some(2),
                single_transaction: true,
                ..Default::default()
            },
            RestoreOptions {
                if_exists: true,
                ..Default::default()
            },
        ];
        for o in restore {
            assert!(
                restore_args(&o, &endpoint(), "f", V16, V16).is_err(),
                "{o:?}"
            );
        }
    }

    #[test]
    fn a_restore_names_its_file_last() {
        let o = RestoreOptions {
            clean: true,
            if_exists: true,
            exit_on_error: true,
            jobs: Some(2),
            ..Default::default()
        };
        let args = restore_args(&o, &endpoint(), "/b/shop.dump", V16, V16).unwrap();
        assert_eq!(
            args.join(" "),
            "--verbose --jobs=2 --clean --if-exists --exit-on-error --host 127.0.0.1 --port 6543 \
             --username app --no-password --dbname dbname='shop' sslmode='require' /b/shop.dump"
        );
    }

    #[test]
    fn a_plain_restore_needs_a_psql_with_restrict() {
        assert!(psql_restricts(V16));
        assert!(!psql_restricts(PgVersion(160_014)));
        assert!(psql_restricts(PgVersion(180_006)));
        assert!(psql_restricts(PgVersion(190_000)));
        assert!(!psql_restricts(PgVersion(130_022)));
        let o = RestoreOptions::default();
        let err = psql_args(&o, &endpoint(), "f.sql", "k1", PgVersion(150_018)).unwrap_err();
        assert!(err.starts_with("psql 15 has no \\restrict"), "{err}");
        let args = psql_args(
            &RestoreOptions {
                single_transaction: true,
                ..o.clone()
            },
            &endpoint(),
            "f.sql",
            "k1",
            V16,
        )
        .unwrap();
        assert_eq!(
            &args[..5],
            [
                "-X",
                "--single-transaction",
                "--command",
                "\\restrict k1",
                "--file"
            ]
        );
        assert!(psql_args(&o, &endpoint(), "f.sql", "k 1", V16).is_err());
        let stop = RestoreOptions {
            exit_on_error: true,
            ..o
        };
        assert!(psql_args(&stop, &endpoint(), "f.sql", "k1", V16).is_err());
    }

    #[test]
    fn the_statistics_flags_need_postgresql_18() {
        let v18 = PgVersion(180_001);
        let with = DumpOptions {
            statistics: Statistics::With,
            ..Default::default()
        };
        assert_eq!(
            dump_args(&with, &endpoint(), "f", V16, V16).unwrap_err(),
            "--statistics needs PostgreSQL 18 or later; the server is 16"
        );
        assert!(
            dump_args(&with, &endpoint(), "f", v18, v18)
                .unwrap()
                .contains(&"--statistics".to_string())
        );
        // pg_dump 18 reads an older server's statistics.
        assert!(
            dump_args(&with, &endpoint(), "f", v18, V16)
                .unwrap()
                .contains(&"--statistics".to_string())
        );
        let restore_with = RestoreOptions {
            statistics: Statistics::With,
            ..Default::default()
        };
        assert!(restore_args(&restore_with, &endpoint(), "f", v18, V16).is_err());
        for content in [DumpContent::SchemaOnly, DumpContent::DataOnly] {
            let dump = DumpOptions {
                content,
                ..with.clone()
            };
            assert!(dump_args(&dump, &endpoint(), "f", v18, v18).is_err());
            let restore = RestoreOptions {
                content,
                ..restore_with.clone()
            };
            assert!(restore_args(&restore, &endpoint(), "f", v18, v18).is_err());
        }
        let only = RestoreOptions {
            statistics: Statistics::Only,
            content: DumpContent::SchemaOnly,
            ..Default::default()
        };
        assert!(restore_args(&only, &endpoint(), "f", v18, v18).is_err());
        let without = RestoreOptions {
            statistics: Statistics::Without,
            ..Default::default()
        };
        let args = restore_args(&without, &endpoint(), "f", v18, v18).unwrap();
        assert!(args.contains(&"--no-statistics".to_string()));
        assert!(
            dump_args(&DumpOptions::default(), &endpoint(), "f", v18, v18)
                .unwrap()
                .iter()
                .all(|a| !a.contains("statistics"))
        );
    }

    #[test]
    fn a_restore_selects_objects_and_entries() {
        let o = RestoreOptions {
            functions: vec!["add(integer, integer)".into()],
            triggers: vec!["audit".into()],
            indexes: vec!["orders_pkey".into()],
            toc: vec![215, 3346],
            ..Default::default()
        };
        assert!(
            restore_args(&o, &endpoint(), "f", V16, V16).is_err(),
            "a selection needs a list"
        );
        let args = restore_args_listed(&o, &endpoint(), "f", Some("/tmp/l"), V16, V16)
            .unwrap()
            .join(" ");
        assert!(args.contains("--use-list=/tmp/l"), "{args}");
        assert!(
            args.contains("--function add(integer, integer) --trigger audit --index orders_pkey"),
            "{args}"
        );
        assert_eq!(toc_list(&[215, 3346]), "215\n3346\n");
        assert!(psql_args(&o, &endpoint(), "f.sql", "k1", V16).is_err());
    }

    #[test]
    fn a_toc_listing_reads() {
        let listing = ";\n; Archive created at 2026-01-01\n;     dbname: shop\n;\n\
                       215; 1259 16386 TABLE public orders app\n\
                       3346; 0 16386 TABLE DATA public orders app\n\
                       2; 3079 16384 EXTENSION - plpgsql\n\
                       ;3347; 0 0 COMMENT - x\n\
                       garbage\n";
        let toc = parse_toc(listing);
        assert_eq!(
            toc,
            vec![
                TocEntry {
                    id: 215,
                    text: "TABLE public orders app".into()
                },
                TocEntry {
                    id: 3346,
                    text: "TABLE DATA public orders app".into()
                },
                TocEntry {
                    id: 2,
                    text: "EXTENSION - plpgsql".into()
                },
            ]
        );
    }

    #[test]
    fn a_database_name_cannot_add_options() {
        let mut e = endpoint();
        e.database = "x' host='evil".into();
        e.sslmode = None;
        assert_eq!(conninfo(&e), r"dbname='x\' host=\'evil'");
        e.database = r"a\b".into();
        assert_eq!(conninfo(&e), r"dbname='a\\b'");
    }

    #[test]
    fn the_command_line_masks_the_password() {
        let args = vec![
            "--file".to_string(),
            "my backup.dump".to_string(),
            "--dbname".to_string(),
            "dbname='shop' password='s3 cr\\'et' sslmode=require".to_string(),
        ];
        let line = command_line("/usr/bin/pg_dump", &args, true);
        assert_eq!(
            line,
            "PGPASSWORD=•••• /usr/bin/pg_dump --file 'my backup.dump' --dbname \
             'dbname='\\''shop'\\'' password=•••• sslmode=require'"
        );
        assert!(!line.contains("s3"));
        assert_eq!(command_line("psql", &["-X".into()], false), "psql -X");
        assert_eq!(mask("password=abc"), "password=••••");
    }

    #[test]
    fn a_file_says_what_it_holds() {
        assert_eq!(sniff(b"PGDMP\x01\x0e", false), Archive::Archive);
        assert_eq!(sniff(b"", true), Archive::Archive);
        let mut tar = vec![0u8; 300];
        tar[257..262].copy_from_slice(b"ustar");
        assert_eq!(sniff(&tar, false), Archive::Archive);
        assert_eq!(
            sniff(b"--\n-- PostgreSQL database dump\n", false),
            Archive::PlainSql
        );
        assert_eq!(by_name("b/shop.SQL "), Archive::PlainSql);
        assert_eq!(by_name("b/shop.dump"), Archive::Archive);
    }

    #[test]
    fn a_plain_restore_refuses_the_archive_options() {
        let o = RestoreOptions {
            clean: true,
            schemas: vec!["sales".into()],
            ..Default::default()
        };
        let err = psql_args(&o, &endpoint(), "f.sql", "k1", V16).unwrap_err();
        assert!(err.ends_with("do not apply to it: schemas, clean"), "{err}");
    }

    #[test]
    fn a_create_restore_connects_through_another_database() {
        let o = RestoreOptions {
            create: true,
            ..Default::default()
        };
        let args = restore_args(&o, &endpoint(), "f", V16, V16)
            .unwrap()
            .join(" ");
        assert!(
            args.contains("--create") && args.contains("dbname='postgres'"),
            "{args}"
        );
        assert_eq!(create_through("postgres"), "template1");
        let listing =
            ";\n; Archive created at 2026-01-01\n;     dbname: my shop\n;     TOC Entries: 9\n";
        assert_eq!(archive_dbname(listing).as_deref(), Some("my shop"));
        assert_eq!(archive_dbname("; nothing"), None);
    }

    #[test]
    fn the_connection_params_go_in_the_conninfo() {
        let mut config = ConnectionConfig::new(crate::conn::DbKind::Postgres);
        config.params.insert("sslrootcert".into(), "/ca.pem".into());
        config.params.insert("application_name".into(), "x".into());
        let e = Endpoint::of(&config, "shop");
        assert_eq!(conninfo(&e), "dbname='shop' sslrootcert='/ca.pem'");
    }

    #[test]
    fn a_script_that_leaves_its_database_is_refused() {
        let scan = |text: &str| {
            let mut scan = PlainScan::default();
            for (i, line) in text.lines().enumerate() {
                scan.line(i as u64 + 1, line);
            }
            scan
        };
        let ok = scan(
            "\\restrict abc\nCREATE TABLE database (id int);\nCOPY t FROM stdin;\n\\unrestrict abc\n",
        );
        assert!(ok.refusal().is_none(), "{:?}", ok.leaves);
        assert_eq!(ok.restrict_lines, vec![1, 4]);
        for bad in [
            "DROP DATABASE other;",
            "SET x = 1;\ncreate\n  database other;",
            "alter database other rename to x;",
            "\\connect other",
            "  \\c other",
        ] {
            assert!(scan(bad).refusal().is_some(), "{bad}");
        }
        assert!(
            scan("DROP DATABASE other;")
                .refusal()
                .unwrap()
                .starts_with("line 1 of the file")
        );
    }

    #[test]
    fn every_error_line_counts_but_the_files_own_restrict() {
        let excused = [1, 40];
        assert!(!script_error(
            "psql:/b/f.sql:1: error: backslash commands are restricted",
            &excused
        ));
        assert!(script_error(
            "psql:/b/f.sql:7: error: backslash commands are restricted",
            &excused
        ));
        assert!(script_error(
            "psql:/b/f.sql:9: ERROR:  relation \"t\" already exists",
            &excused
        ));
        assert!(script_error(
            "psql: error: connection to server failed",
            &excused
        ));
        assert!(!script_error("SET", &excused));
    }
}
