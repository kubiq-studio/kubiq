//! `export_table` and `import_table`: a table to a file or a file to a table, over `COPY`, for an
//! advanced PostgreSQL connection.
//!
//! The file is always inside the project's folder: an agent names it relative to the project,
//! and the path is resolved and contained by [`crate::files::path`]. The host streams it through
//! the driver ([`crate::db::copy`]), so no server-side path is involved.
//!
//! `export_table` is answered by both servers and runs at once. It reads the table and writes
//! only the named file, and only a new one: a file that is there, or a path under `.git`, is
//! refused, so an agent cannot overwrite a project file without a confirm. `import_table` is the
//! write server's alone and waits for the user's *Apply* like every write (`D262`). Its confirm
//! names the table, the file and the database.

use std::time::Duration;

use serde_json::{Value, json};

use kubiq_proto::db::{AdminFeature, CopyDirection, CopyOptions, CopySource, CopySpec};

use super::confirm::{PendingWrite, Write};
use super::{Args, SqlReach, Who, advanced, failure_text, file, toon_of};
use crate::db::copy::{CopyReport, summary};

/// A copy's time limit when the agent does not say.
const DEFAULT_TIMEOUT_MS: u64 = 15 * 60 * 1_000;

/// The table, the columns and the options of a call.
fn spec_of(args: &Args, direction: CopyDirection) -> Result<CopySpec, String> {
    let options = args.0.get("options").cloned().unwrap_or_else(|| json!({}));
    if !options.is_object() {
        return Err("'options' is an object of COPY options".to_string());
    }
    let options: CopyOptions =
        serde_json::from_value(options).map_err(|e| format!("'options' could not be read: {e}"))?;
    let columns = match args.0.get("columns") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => list
            .iter()
            .map(|c| {
                c.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "'columns' is a list of column names".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("'columns' is a list of column names".to_string()),
    };
    Ok(CopySpec {
        direction,
        source: CopySource::Table {
            schema: args
                .optional("schema")?
                .unwrap_or_else(|| "public".to_string()),
            name: args.name("table")?,
            columns,
        },
        options,
    })
}

fn timeout_of(args: &Args) -> Result<Duration, String> {
    Ok(Duration::from_millis(
        args.integer("timeout_ms", 1_000, 3_600_000)?
            .unwrap_or(DEFAULT_TIMEOUT_MS),
    ))
}

/// `export_table`: runs at once, on either server.
pub(super) fn export_table(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &SqlReach,
) -> Result<Value, String> {
    let timeout = timeout_of(args)?;
    let conn = advanced(write, who, args, reach, "export_table", AdminFeature::Copy)?;
    let database = args.optional("database")?.or_else(|| conn.database.clone());
    let spec = spec_of(args, CopyDirection::Export)?;
    // Checked here, so a bad option never reaches the server.
    spec.render(kubiq_db::pg::version::PgVersion::major(99))
        .map_err(|e| format!("invalid export: {e}"))?;
    let rel = args.required_text("path")?.trim().to_string();
    let path = crate::files::path::resolve_for_write(&who.path, &rel)
        .map_err(|e| format!("'path' must name a file inside the project: {e}"))?;
    let root = std::fs::canonicalize(&who.path).unwrap_or_else(|_| who.path.clone());
    let in_git = |p: &std::path::Path| {
        p.strip_prefix(&root)
            .unwrap_or(p)
            .components()
            .any(|c| c.as_os_str() == ".git")
    };
    if in_git(std::path::Path::new(&rel)) || in_git(&path) {
        return Err("'path' must not be inside .git".to_string());
    }
    if std::fs::symlink_metadata(&path).is_ok() {
        return Err(format!(
            "'{rel}' is there already: export_table writes a new file only. Name another file."
        ));
    }
    let report = reach.db.copy(
        who.project,
        &who.path,
        conn.id,
        database,
        spec,
        path,
        None,
        timeout,
    );
    match report.result {
        Ok(outcome) => toon_of(&json!({
            "status": "done",
            "file": rel,
            "bytes": outcome.bytes,
            "summary": summary(CopyDirection::Export, &outcome),
            "statement": report.statement,
        })),
        Err(failure) => Err(format!("The export failed: {}", failure_text(&failure))),
    }
}

/// `import_table`: filed for the user's confirm.
pub(super) fn import_table(who: &Who, args: &Args, reach: &SqlReach) -> Result<Value, String> {
    let timeout = timeout_of(args)?;
    let caller = who.caller()?;
    let conn = advanced(true, who, args, reach, "import_table", AdminFeature::Copy)?;
    let database = args.optional("database")?.or_else(|| conn.database.clone());
    let spec = spec_of(args, CopyDirection::Import)?;
    let statement = spec
        .render(kubiq_db::pg::version::PgVersion::major(99))
        .map_err(|e| format!("invalid import: {e}"))?;
    let rel = args.required_text("path")?.trim().to_string();
    let path = crate::files::path::resolve(&who.path, &rel)
        .map_err(|e| format!("'path' must name a file inside the project: {e}"))?;
    if !path.is_file() {
        return Err(format!("'{rel}' is not a file"));
    }
    let digest = super::utility::fingerprint(&path)?;
    file(
        reach,
        PendingWrite {
            caller,
            tool: "import_table",
            conn,
            database,
            preview: vec![statement],
            write: Write::Import {
                spec,
                path,
                file: rel,
                digest,
                timeout,
            },
            decision: None,
        },
    )
}

/// The outcome of a confirmed `import_table`.
pub(super) fn import_report(report: &CopyReport) -> String {
    let mut text = match &report.result {
        Ok(outcome) => format!(
            "Done in {:.1} s: {}.",
            report.elapsed_ms as f64 / 1_000.0,
            summary(CopyDirection::Import, outcome)
        ),
        Err(failure) => format!(
            "The import failed, and no row was kept: {}",
            failure_text(failure)
        ),
    };
    if let Some(statement) = &report.statement {
        text.push_str(&format!("\nStatement: {statement}"));
    }
    if !report.lines.is_empty() {
        text.push_str("\nServer notices:");
        for (at, line) in report.lines.iter().enumerate() {
            if at == crate::db::maintenance::REPORT_HEAD && report.omitted > 0 {
                text.push_str(&format!("\n… {} lines omitted", report.omitted));
            }
            text.push('\n');
            text.push_str(&line.line());
        }
    }
    text
}
