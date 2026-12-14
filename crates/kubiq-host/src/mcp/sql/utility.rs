//! `backup_database` and `restore_database`: one database to a file with `pg_dump`, or an archive
//! into one database with `pg_restore`, for an advanced PostgreSQL connection.
//!
//! Both are the write server's alone, and both wait for the user's *Apply* like every write
//! (`D262`). A backup writes a file and a restore changes the database, so neither runs at once.
//! The confirm names the connection, the database and the file, and shows the command line.
//!
//! The file is always inside the project's folder (`D264`). The agent names it relative to the
//! project. [`crate::files::path`] resolves it and keeps it inside. The host runs the tool
//! ([`crate::db::utility`]).
//!
//! - **A backup never replaces a file.** A file that is already there is refused.
//! - **A restore reads an archive only.** A plain SQL file can hold any statement, and the confirm
//!   would not show them. The agent runs such a file's statements with the SQL tools, which show
//!   each one.
//! - **The archive the user confirms is the one that runs.** The confirm keeps the file's SHA-256
//!   ([`fingerprint`]). The run copies the archive to a private temporary folder, checks the
//!   copy's SHA-256, and restores from the copy. A file that changed is refused, and a change
//!   after the check does not reach `pg_restore`. The copy takes as much disk as the archive.
//! - **With `create`, the confirm names the archive's database.** The archive's database name
//!   must be the call's `database`.

use std::io::Read;
use std::path::{Component, Path};
use std::time::Duration;

use serde_json::{Value, json};

use kubiq_db::pg::dump::{self, Archive, DumpOptions, RestoreOptions};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::AdminFeature;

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
    if rel.is_empty() || path.is_absolute() || path.components().any(|c| c == Component::ParentDir)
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
    let conn = advanced(
        true,
        who,
        args,
        reach,
        "backup_database",
        AdminFeature::Backup,
    )?;
    let database = database_of(args, conn.database.clone())?;
    let options: DumpOptions = options_of(args)?;
    let rel = rel_file(args)?;
    let path = crate::files::path::resolve_for_create(&who.path, &rel)
        .map_err(|e| format!("'file' must name a file inside the project: {e}"))?;
    if path.exists() {
        return Err(format!(
            "'{rel}' is already there; a backup goes to a new file"
        ));
    }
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
                digest: None,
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
    let conn = advanced(
        true,
        who,
        args,
        reach,
        "restore_database",
        AdminFeature::Backup,
    )?;
    let database = database_of(args, conn.database.clone())?;
    let options: RestoreOptions = options_of(args)?;
    let rel = rel_file(args)?;
    let path = crate::files::path::resolve(&who.path, &rel)
        .map_err(|e| format!("'file' must name a file inside the project: {e}"))?;
    if crate::db::utility::what_file(&path).map_err(|f| failure_text(&f))? == Archive::PlainSql {
        return Err(
            "the file is a plain SQL script: it can hold any statement, and the confirm \
                    would not show them; read it, and run its statements with execute, which \
                    shows each one"
                .to_string(),
        );
    }
    let endpoint = reach
        .db
        .endpoint(who.project, &who.path, conn.id, &database)
        .map_err(|f| failure_text(&f))?;
    // A selection of entries: the run writes the list file in a temporary folder.
    let list = (!options.toc.is_empty()).then_some("entries.list");
    let args = dump::restore_args_listed(&options, &endpoint, &rel, list, PREVIEW, PREVIEW)
        .map_err(|e| format!("invalid restore: {e}"))?;
    if options.create {
        let name = crate::db::utility::archive_database(&path).map_err(|f| failure_text(&f))?;
        if name != database {
            return Err(format!(
                "with create, the archive makes database '{name}': set 'database' to '{name}'"
            ));
        }
    }
    let digest = fingerprint(&path)?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "restore_database",
            conn,
            database: Some(database),
            preview: vec![dump::command_line("pg_restore", &args, false)],
            write: Write::Utility {
                task: Task::Restore(options),
                file: rel,
                digest: Some(digest),
                timeout,
            },
            decision: None,
        },
    )
}

/// SHA-256 of a file's bytes, or of every file of a directory archive in name order, each name
/// with its bytes.
pub(super) fn fingerprint(path: &Path) -> Result<Vec<u8>, String> {
    use sha2::{Digest, Sha256};
    let unreadable = |e: std::io::Error| format!("'{}' cannot be read: {e}", path.display());
    let mut hasher = Sha256::new();
    let mut files = Vec::new();
    if path.is_dir() {
        for entry in std::fs::read_dir(path).map_err(unreadable)? {
            files.push(entry.map_err(unreadable)?.path());
        }
        files.sort();
    } else {
        files.push(path.to_path_buf());
    }
    let mut buf = vec![0u8; 64 * 1024];
    for file in files {
        hasher.update(file.file_name().unwrap_or_default().as_encoded_bytes());
        let mut f = std::fs::File::open(&file).map_err(unreadable)?;
        loop {
            let n = f.read(&mut buf).map_err(unreadable)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    }
    Ok(hasher.finalize().to_vec())
}

/// Run a confirmed backup or restore.
#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    reach: &SqlReach,
    who: &Who,
    conn: kubiq_proto::ids::DbConnId,
    database: Option<String>,
    task: &Task,
    rel: &str,
    digest: Option<&[u8]>,
    timeout: Duration,
) -> String {
    let Some(database) = database else {
        return "The job did not run: it names no database.".to_string();
    };
    // A restore reads a private copy of the archive, and the copy is what the fingerprint checks:
    // a change to the project's file after this check cannot reach `pg_restore`. The job owns the
    // copy's folder, so the copy stays until the tool ends, even after the timeout.
    let mut copy = None;
    if let Some(digest) = digest {
        let copied = crate::db::utility::Scratch::new()
            .map_err(|f| failure_text(&f))
            .and_then(|s| {
                let path =
                    crate::files::path::resolve(&who.path, rel).map_err(|e| e.to_string())?;
                let made = s.copy_of(&path).map_err(|f| failure_text(&f))?;
                Ok((s, made))
            });
        let (scratch, made) = match copied {
            Ok(copied) => copied,
            Err(why) => return format!("The job did not run: {why}"),
        };
        if fingerprint(&made).as_deref() != Ok(digest) {
            return "The job did not run: the file changed after the confirm.".to_string();
        }
        copy = Some((scratch, made));
    }
    let done = reach.db.utility_from(
        who.project,
        &who.path,
        conn,
        database,
        rel,
        copy,
        task.clone(),
        timeout,
    );
    report(&done)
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
