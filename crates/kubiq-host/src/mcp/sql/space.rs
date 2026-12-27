//! The databases as a space reaches them.
//!
//! A space gets only the connections that the user selected for it, each with the definition that it
//! had then ([`scoped`], [`crate::db::AgentDb`]). A write asks the user in the window of the space and
//! runs in the call itself ([`confirmed`]). An agent never comes through here.

use kubiq_db::conn::DbKind;
use kubiq_proto::ids::ProjectId;
use serde_json::Value;

use super::confirm::{PendingWrite, Write};
use super::{AgentFacts, Args, SqlReach, Who, engine, resolve, run_write};
use crate::db::agent::{AgentConn, definition};
use crate::db::store::StoredConnection;
use crate::mcp::space_user::{Pickable, SpaceUser, Step, one_line};

/// Words of SQL that can reach more than the tables of the connection.
const REACHING: &[&str] = &[
    "attach",
    "bulk",
    "copy",
    "dblink",
    "dblink_exec",
    "dumpfile",
    "infile",
    "lo_export",
    "lo_import",
    "load_extension",
    "load_file",
    "opendatasource",
    "openquery",
    "openrowset",
    "outfile",
    "pg_read_binary_file",
    "pg_read_file",
    "program",
    "sp_oacreate",
    "xp_cmdshell",
];

/// The id of a connection in the list that the user selects from. A changed definition is another
/// entry, so the user selects again.
pub(crate) fn instance_id(project: ProjectId, conn: &StoredConnection) -> String {
    format!("{}#{}", conn.id, definition(project, conn))
}

/// Where a connection leads, for the user alone.
pub(crate) fn address(conn: &StoredConnection) -> String {
    let c = &conn.config;
    let mut out = match &c.path {
        Some(path) if c.kind == DbKind::Sqlite => path.display().to_string(),
        _ => c.effective_host().to_string(),
    };
    if let Some(instance) = &c.instance {
        out = format!("{out}\\{instance}");
    }
    if let Some(port) = c.effective_port() {
        out = format!("{out}:{port}");
    }
    if let Some(user) = &c.user {
        out.push_str(&format!(", account {user}"));
    }
    if conn.ssh.is_some() {
        out.push_str(", over SSH");
    }
    for (key, value) in &c.params {
        out.push_str(&format!(", {key}={value}"));
    }
    one_line(&out)
}

/// `reach` for one call of `tool`: whole for an agent. For a space it holds only the connections that
/// the user selected, and the first call opens the dialog.
pub(super) fn scoped(
    facts: &AgentFacts,
    who: &Who,
    reach: &SqlReach,
    tool: &str,
) -> Result<Option<SqlReach>, String> {
    let Some(user) = &facts.space_user else {
        return Ok(None);
    };
    // These work with what the call holds, and reach no server.
    let ids = match tool {
        "preview_changes" | "analyze_plan" => Vec::new(),
        _ => user.selected(Pickable::Database)?,
    };
    let mut these = reach.db.definitions(who.project, &who.path);
    these.retain(|conn| ids.contains(&instance_id(who.project, conn)));
    Ok(Some(SqlReach {
        db: reach.db.only(these),
        space: Some(user.clone()),
        ..reach.clone()
    }))
}

/// The database that binds a space on this connection. `None` when the connection names none, or is one
/// file.
fn own_database(kind: DbKind, database: Option<&str>) -> Option<&str> {
    database.filter(|name| kind != DbKind::Sqlite && !name.is_empty())
}

/// Refuse another database of the same server than the one that the user selected.
pub(super) fn same_database(conn: &AgentConn, wanted: Option<&str>) -> Result<(), String> {
    match (own_database(conn.kind, conn.database.as_deref()), wanted) {
        (Some(own), Some(other)) if own != other => Err(format!(
            "not allowed: the database '{other}'. The selected connection '{}' is for the database '{own}' only",
            conn.name
        )),
        _ => Ok(()),
    }
}

/// The arguments of a call of a space, with the connection and the database that they mean written into
/// them, or an error when they name another database of the server. `None` for an agent, and when the
/// connection names no database.
pub(super) fn on_its_database(
    write: bool,
    tool: &str,
    who: &Who,
    arguments: &Value,
    reach: &SqlReach,
) -> Result<Option<Value>, String> {
    if !who.space {
        return Ok(None);
    }
    let args = Args(arguments);
    let named = args.optional("connection")?;
    // A text that nobody ties to a connection stays without one.
    if named.is_none() && matches!(tool, "preview_changes" | "analyze_plan") {
        return Ok(None);
    }
    // Without a connection the tool gives the reason itself, or it needs none.
    let Ok(conn) = resolve(write, who, reach, named) else {
        return Ok(None);
    };
    let Some(own) = own_database(conn.kind, conn.database.as_deref()) else {
        return Ok(None);
    };
    same_database(&conn, args.optional("database")?.as_deref())?;
    // `object_properties` and `object_ddl` name a database as the object.
    if arguments["kind"].as_str().map(str::trim) == Some("database") {
        same_database(&conn, args.optional("name")?.as_deref())?;
    }
    let mut bound = arguments.clone();
    if let Value::Object(map) = &mut bound {
        map.insert("connection".into(), conn.id.to_string().into());
        map.insert("database".into(), own.into());
    }
    Ok(Some(bound))
}

/// What a selection of this connection opens, for the user alone.
pub(crate) fn opens(conn: &StoredConnection) -> Option<String> {
    let c = &conn.config;
    let own = own_database(c.kind, c.database.as_deref());
    Some(match (c.kind, own) {
        (DbKind::Sqlite, _) => return None,
        (_, None) => "all databases of the server that the account can read".into(),
        // One statement can name tables of each of them.
        (DbKind::MySql | DbKind::MsSql | DbKind::Databricks, Some(own)) => format!(
            "database {}, and SQL text can name the other databases that the account can read",
            one_line(own)
        ),
        (_, Some(own)) => format!("database {}", one_line(own)),
    })
}

/// Ask the user, and run exactly what the dialog showed. The answer is the one of the call.
pub(super) fn confirmed(
    user: &SpaceUser,
    reach: &SqlReach,
    write: &PendingWrite,
) -> Result<Value, String> {
    let title = match &write.write {
        Write::Statements { .. } | Write::Rows { .. } | Write::Docs { .. } => "Write to a database",
        Write::Changes { .. } => "Change the structure or the roles of a database",
        Write::Signal {
            terminate: true, ..
        } => "End a session of a database server",
        Write::Signal { .. } => "Cancel a query of a database server",
        Write::Explain { .. } => "Run a statement to measure it",
        Write::Maintenance { .. }
        | Write::Import { .. }
        | Write::Utility { .. }
        | Write::File { .. } => return Err(format!("not allowed in a space: `{}`.", write.tool)),
    };
    if write.conn.kind == DbKind::Sqlite {
        for sql in &write.preview {
            sqlite_stays(sql)?;
        }
    }
    let stored = reach
        .db
        .definitions(write.caller.project, &write.caller.path);
    let stored = stored.iter().find(|one| one.id == write.conn.id);
    let stored = stored.ok_or("the connection is not there any more")?;
    user.confirm(Step {
        title: title.into(),
        body: body(write, &address(stored)),
        runs: false,
    })?;
    // The handle still holds the definition that the dialog showed, and dials no other one. The
    // session is new, so no earlier call changed what the text means.
    let once = reach.db.once();
    let reach = SqlReach {
        db: (*once).clone(),
        ..reach.clone()
    };
    run_write(&reach, write).map(Value::String)
}

/// The text of the dialog. The lines of Kubiq come first and each is one line, and the SQL is the end.
fn body(write: &PendingWrite, address: &str) -> String {
    let mut out = format!(
        "Connection: {}\nServer: {}, {address}\nDatabase: {}\nAction: {}\n",
        one_line(&write.conn.name),
        engine(write.conn.kind),
        one_line(&write.database_label()),
        one_line(&write.summary()),
    );
    let found = reaching(&write.preview);
    if !found.is_empty() {
        out.push_str(&format!(
            "Warning: can reach files, programs or other databases with {}.\n",
            found.join(", ")
        ));
    }
    out.push_str(
        "Triggers and functions of the server can do more than the text shows. Statements before an \
         error can stay applied.\n",
    );
    let all = write.preview.len();
    for (at, sql) in write.preview.iter().enumerate() {
        match all {
            1 => out.push_str("\nText:\n"),
            _ => out.push_str(&format!("\nText {} of {all}:\n", at + 1)),
        }
        out.push_str(sql);
        out.push('\n');
    }
    out
}

/// Each word of [`REACHING`] in the text, also in a comment or a name. It is a hint, not a guard.
fn reaching(preview: &[String]) -> Vec<&'static str> {
    let text = preview.join("\n").to_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .collect();
    let there = |word: &&&str| words.contains(*word);
    REACHING.iter().filter(there).copied().collect()
}

/// SQLite runs inside Kubiq, so these would open or make any file of the user.
pub(super) fn sqlite_stays(sql: &str) -> Result<(), String> {
    let dialect = kubiq_db::sql::Dialect::Sqlite;
    let split = kubiq_db::sql::analyze(sql, dialect).statements;
    // A text that the parser cannot split counts as one statement.
    let whole = std::iter::once(sql);
    let parts = split.iter().filter_map(|s| sql.get(s.byte_range.clone()));
    for part in whole.chain(parts).chain(sql.split(';')) {
        let words = plain_words(part);
        let first = words.first().map(String::as_str);
        let into = first == Some("vacuum") && words.iter().any(|w| w == "into");
        if first == Some("attach") || into {
            return Err("`ATTACH` and `VACUUM INTO` can use files outside the project, so they are refused.".into());
        }
    }
    // The answer would be the path of the file.
    if sql.to_lowercase().contains("database_list") {
        return Err("`database_list` names files of this computer, so it is refused.".into());
    }
    Ok(())
}

/// The words of a statement in lower case, without its comments.
fn plain_words(sql: &str) -> Vec<String> {
    let mut text = String::new();
    let mut rest = sql;
    while !rest.is_empty() {
        let end = if rest.starts_with("--") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |at| at + 2)
        } else {
            let next = rest.chars().next().map_or(1, char::len_utf8);
            text.push_str(&rest[..next]);
            rest = &rest[next..];
            continue;
        };
        text.push(' ');
        rest = &rest[end..];
    }
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_opens_no_other_file() {
        for bad in [
            "ATTACH DATABASE '/home/ann/x.db' AS x",
            "  /* a */ aTtAcH '/x' AS x",
            "-- a\nATTACH '/x' AS x",
            "SELECT 1; ATTACH '/x' AS x",
            "VACUUM INTO '/home/ann/x.db'",
            "vacuum main/**/into '/x'",
            "PRAGMA database_list",
            "SELECT file FROM pragma_database_list",
        ] {
            assert!(sqlite_stays(bad).is_err(), "{bad}");
        }
        for good in [
            "VACUUM",
            "UPDATE t SET note = 'attach it'",
            "SELECT attach FROM mail",
            "INSERT INTO vacuum VALUES (1)",
        ] {
            sqlite_stays(good).unwrap_or_else(|why| panic!("{good}: {why}"));
        }
    }

    #[test]
    fn the_dialog_names_what_can_reach_more_than_the_tables() {
        let found = |sql: &str| reaching(&[sql.to_string()]);
        assert_eq!(found("COPY t TO PROGRAM 'sh'"), ["copy", "program"]);
        assert_eq!(found("select 1 INTO OUTFILE '/x'"), ["outfile"]);
        assert_eq!(found("EXEC xp_cmdshell 'dir'"), ["xp_cmdshell"]);
        assert!(found("DELETE FROM copies").is_empty());
    }
}
