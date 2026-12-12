//! `backup_database` and `restore_database`: one database to a file with `pg_dump`, or a file
//! into one database with `pg_restore` or `psql`, for an advanced PostgreSQL connection.
//!
//! Both are the write server's alone, and both wait for the user's *Apply* like every write
//! (`D262`). A backup writes a file and a restore changes the database, so neither runs at once.
//! The confirm names the connection, the database and the file, and shows the command line.
//!
//! The file is always inside the project's folder (`D264`). The agent names it relative to the
//! project. [`crate::files::path`] resolves it and keeps it inside. The host runs the tool
//! ([`crate::db::utility`]).

use std::path::{Component, Path};
use std::time::Duration;

use serde_json::{Value, json};

use kubiq_db::pg::dump::{self, Archive, DumpOptions, RestoreOptions};
use kubiq_db::pg::version::PgVersion;

use super::confirm::{PendingWrite, Write};
use super::{Args, SqlReach, Who, advanced, failure_text, file};
use crate::db::maintenance::MaintenanceReport;
use crate::db::utility::Task;

/// A job's time limit when the agent does not say.
const DEFAULT_TIMEOUT_MS: u64 = 60 * 60 * 1_000;
/// The longest an agent may ask for.
const MAX_TIMEOUT_MS: u64 = 6 * 60 * 60 * 1_000;
/// The version the preview is rendered for. The run renders again for the found tool and the
/// server.
const PREVIEW: PgVersion = PgVersion::major(99);

fn timeout_of(args: &Args) -> Result<Duration, String> {
    Ok(Duration::from_millis(
        args.integer("timeout_ms", 1_000, MAX_TIMEOUT_MS)?
            .unwrap_or(DEFAULT_TIMEOUT_MS),
    ))
}

/// `options`, read into a tool's option structure.
fn options_of<T: serde::de::DeserializeOwned>(args: &Args) -> Result<T, String> {
    let options = args.0.get("options").cloned().unwrap_or_else(|| json!({}));
    if !options.is_object() {
        return Err("'options' is an object of the tool's options".to_string());
    }
    serde_json::from_value(options).map_err(|e| format!("'options' could not be read: {e}"))
}

/// `file`: relative to the project, with no `..`.
fn rel_file(args: &Args) -> Result<String, String> {
    let rel = args.required_text("file")?.trim().to_string();
    let path = Path::new(&rel);
    if rel.is_empty()
        || path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err("'file' is a path relative to the project's folder, without '..'".to_string());
    }
    Ok(rel)
}

/// The database a call means: `database`, else the connection's own.
fn database_of(args: &Args, configured: Option<String>) -> Result<String, String> {
    args.optional("database")?
        .or(configured)
        .ok_or_else(|| "'database' is needed: the connection names none".to_string())
}

/// `backup_database`: filed for the user's confirm.
pub(super) fn backup_database(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let timeout = timeout_of(args)?;
    let caller = who.caller()?;
    let conn = advanced(true, who, args, reach)?;
    let database = database_of(args, conn.database.clone())?;
    let options: DumpOptions = options_of(args)?;
    let rel = rel_file(args)?;
    let endpoint = reach
        .db
        .endpoint(who.project, &who.path, conn.id, &database)
        .map_err(|f| failure_text(&f))?;
    let args = dump::dump_args(&options, &endpoint, &rel, PREVIEW, PREVIEW)
        .map_err(|e| format!("invalid backup: {e}"))?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "backup_database",
            conn,
            database: Some(database),
            preview: vec![dump::command_line("pg_dump", &args, false)],
            write: Write::Utility {
                task: Task::Backup(options),
                file: rel,
                timeout,
            },
            decision: None,
        },
    )
}

/// `restore_database`: filed for the user's confirm. The file must exist: what it holds decides
/// the tool.
pub(super) fn restore_database(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let timeout = timeout_of(args)?;
    let caller = who.caller()?;
    let conn = advanced(true, who, args, reach)?;
    let database = database_of(args, conn.database.clone())?;
    let options: RestoreOptions = options_of(args)?;
    let rel = rel_file(args)?;
    let path = crate::files::path::resolve(&who.path, &rel)
        .map_err(|e| format!("'file' must name a file inside the project: {e}"))?;
    let kind = crate::db::utility::what_file(&path).map_err(|f| failure_text(&f))?;
    let endpoint = reach
        .db
        .endpoint(who.project, &who.path, conn.id, &database)
        .map_err(|f| failure_text(&f))?;
    let (program, args) = match kind {
        Archive::Archive => (
            "pg_restore",
            dump::restore_args(&options, &endpoint, &rel, PREVIEW, PREVIEW),
        ),
        Archive::PlainSql => (
            "psql",
            dump::psql_args(&options, &endpoint, &rel, "KEY", PREVIEW),
        ),
    };
    let args = args.map_err(|e| format!("invalid restore: {e}"))?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "restore_database",
            conn,
            database: Some(database),
            preview: vec![dump::command_line(program, &args, false)],
            write: Write::Utility {
                task: Task::Restore(options),
                file: rel,
                timeout,
            },
            decision: None,
        },
    )
}

/// Run a confirmed backup or restore.
pub(super) fn run(
    reach: &SqlReach,
    who: &Who,
    conn: kubiq_proto::ids::DbConnId,
    database: Option<String>,
    task: &Task,
    rel: &str,
    timeout: Duration,
) -> String {
    let Some(database) = database else {
        return "The job did not run: it names no database.".to_string();
    };
    report(&reach.db.utility(
        who.project,
        &who.path,
        conn,
        database,
        rel,
        task.clone(),
        timeout,
    ))
}

/// How a confirmed job went: the outcome, the command line, the tool's output.
fn report(report: &MaintenanceReport) -> String {
    let mut text = match &report.result {
        Ok(()) => format!("Done in {:.1} s.", report.elapsed_ms as f64 / 1_000.0),
        Err(failure) => format!("The job failed: {}", failure_text(failure)),
    };
    if let Some(command) = &report.statement {
        text.push_str(&format!("\nCommand: {command}"));
    }
    if !report.lines.is_empty() {
        text.push_str("\nOutput:");
        for line in report.notice_lines() {
            text.push('\n');
            text.push_str(&line);
        }
    }
    text
}
