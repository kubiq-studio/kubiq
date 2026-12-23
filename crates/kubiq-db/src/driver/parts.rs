//! `Connection::parts` — what a table has besides columns: its primary key, its other constraints,
//! its indexes and its triggers. One catalog query per family and engine, run by the driver
//! through its own unlogged catalog path, for one table or for a whole schema.
//!
//! | Engine | Constraints | Indexes | Triggers |
//! |---|---|---|---|
//! | PostgreSQL | primary, unique, foreign, check, exclusion | all | user triggers |
//! | MySQL / MariaDB | primary, unique, foreign; check where the server lists them | all | all |
//! | SQLite | primary, unique, foreign; the engine lists no checks | all | all |
//! | SQL Server | primary, unique, foreign, check | all but heaps | all |
//! | Databricks | primary, foreign (informational) | none | none |

use super::structure::Rows;
use super::{DbError, Result};
use crate::conn::DbKind;
use crate::model::{PartKind, TablePart};

/// The parts of the tables of `schema` (of `database` where there is no schema level), or of
/// `table` alone, each with its table's name. Ordered by table, family and name.
///
/// A family the server refuses is left out, and said in the log: an old server without check
/// constraints in its catalog still lists the rest.
pub(super) fn read(
    kind: DbKind,
    database: &str,
    schema: Option<&str>,
    table: Option<&str>,
    mut run: impl FnMut(&str) -> Result<Rows>,
) -> Result<Vec<(String, TablePart)>> {
    let mut out = Vec::new();
    for sql in queries(kind, database, schema, table) {
        let rows = match run(&sql) {
            Ok(rows) => rows,
            Err(error @ (DbError::Disconnected(_) | DbError::Timeout | DbError::Cancelled)) => {
                return Err(error);
            }
            Err(error) => {
                tracing::debug!("a part of a table's structure was not read: {error}");
                continue;
            }
        };
        out.extend(rows.into_iter().filter_map(part));
    }
    out.sort_by(|(a, x), (b, y)| (a, x.kind, &x.name).cmp(&(b, y.kind, &y.name)));
    Ok(out)
}

/// A row: table, kind code, name, detail.
fn part(row: Vec<Option<String>>) -> Option<(String, TablePart)> {
    let mut cells = row.into_iter();
    let table = cells.next()??;
    let kind = match cells.next()??.trim() {
        "pk" => PartKind::PrimaryKey,
        "uq" => PartKind::Unique,
        "fk" => PartKind::ForeignKey,
        "ck" => PartKind::Check,
        "ui" => PartKind::UniqueIndex,
        "ix" => PartKind::Index,
        "tr" => PartKind::Trigger,
        _ => return None,
    };
    let name = cells.next()?.unwrap_or_default();
    let detail = cells.next()?.unwrap_or_default();
    Some((
        table,
        TablePart {
            kind,
            name,
            detail: detail.trim().to_string(),
        },
    ))
}

fn queries(
    kind: DbKind,
    database: &str,
    schema: Option<&str>,
    table: Option<&str>,
) -> Vec<String> {
    match kind {
        DbKind::Postgres => postgres(schema.unwrap_or("public"), table),
        DbKind::MySql => mysql(database, table),
        DbKind::Sqlite => sqlite(database, table),
        DbKind::MsSql => mssql(database, schema.unwrap_or("dbo"), table),
        DbKind::Databricks => databricks(database, schema.unwrap_or("default"), table),
        DbKind::MongoDb | DbKind::Cosmos => Vec::new(),
    }
}

fn postgres(schema: &str, table: Option<&str>) -> Vec<String> {
    let lit = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let of = format!(
        "JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = {}{}",
        lit(schema),
        table.map_or(String::new(), |t| format!(" AND c.relname = {}", lit(t)))
    );
    vec![
        format!(
            "SELECT c.relname::text, CASE con.contype WHEN 'p' THEN 'pk' WHEN 'u' THEN 'uq' \
                    WHEN 'f' THEN 'fk' ELSE 'ck' END, con.conname::text, \
                    regexp_replace(pg_get_constraintdef(con.oid), \
                                   '^(PRIMARY KEY|UNIQUE|FOREIGN KEY|CHECK) ', '') \
             FROM pg_constraint con JOIN pg_class c ON c.oid = con.conrelid {of} \
               AND con.contype IN ('p', 'u', 'f', 'c', 'x')"
        ),
        format!(
            "SELECT c.relname::text, CASE WHEN i.indisunique THEN 'ui' ELSE 'ix' END, \
                    ic.relname::text, substring(pg_get_indexdef(i.indexrelid) from ' USING (.*)$') \
             FROM pg_index i JOIN pg_class c ON c.oid = i.indrelid \
             JOIN pg_class ic ON ic.oid = i.indexrelid {of} AND c.relkind <> 't'"
        ),
        // The timing and the events are bits of `tgtype`.
        format!(
            "SELECT c.relname::text, 'tr', t.tgname::text, \
                    CASE WHEN t.tgtype & 2 <> 0 THEN 'before' WHEN t.tgtype & 64 <> 0 \
                         THEN 'instead of' ELSE 'after' END || ' ' || concat_ws(', ', \
                      CASE WHEN t.tgtype & 4 <> 0 THEN 'insert' END, \
                      CASE WHEN t.tgtype & 16 <> 0 THEN 'update' END, \
                      CASE WHEN t.tgtype & 8 <> 0 THEN 'delete' END, \
                      CASE WHEN t.tgtype & 32 <> 0 THEN 'truncate' END) \
             FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid {of} AND NOT t.tgisinternal"
        ),
    ]
}

fn mysql(database: &str, table: Option<&str>) -> Vec<String> {
    let lit = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"));
    let d = lit(database);
    let only = |col: &str| table.map_or(String::new(), |t| format!(" AND {col} = {}", lit(t)));
    vec![
        // `PRIMARY` is the key itself, so it is not an index too.
        format!(
            "SELECT TABLE_NAME, IF(INDEX_NAME = 'PRIMARY', 'pk', IF(MIN(NON_UNIQUE) = 0, 'ui', 'ix')), \
               INDEX_NAME, CONCAT(IF(INDEX_NAME = 'PRIMARY', '', CONCAT(LOWER(MIN(INDEX_TYPE)), ' ')), \
                 '(', GROUP_CONCAT(COALESCE(COLUMN_NAME, 'expression') \
                                   ORDER BY SEQ_IN_INDEX SEPARATOR ', '), ')') \
             FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = {d}{} \
             GROUP BY TABLE_NAME, INDEX_NAME",
            only("TABLE_NAME")
        ),
        format!(
            "SELECT TABLE_NAME, IF(MIN(REFERENCED_TABLE_NAME) IS NULL, 'uq', 'fk'), \
               CONSTRAINT_NAME, CONCAT('(', \
                 GROUP_CONCAT(COLUMN_NAME ORDER BY ORDINAL_POSITION SEPARATOR ', '), ')', \
                 IF(MIN(REFERENCED_TABLE_NAME) IS NULL, '', CONCAT(' REFERENCES ', \
                   IF(MIN(REFERENCED_TABLE_SCHEMA) = {d}, '', \
                      CONCAT(MIN(REFERENCED_TABLE_SCHEMA), '.')), MIN(REFERENCED_TABLE_NAME), '(', \
                   GROUP_CONCAT(REFERENCED_COLUMN_NAME ORDER BY ORDINAL_POSITION SEPARATOR ', '), \
                   ')'))) \
             FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = {d} AND CONSTRAINT_NAME <> 'PRIMARY'{} \
             GROUP BY TABLE_NAME, CONSTRAINT_NAME",
            only("TABLE_NAME")
        ),
        format!(
            "SELECT t.TABLE_NAME, 'ck', c.CONSTRAINT_NAME, c.CHECK_CLAUSE \
             FROM information_schema.TABLE_CONSTRAINTS t \
             JOIN information_schema.CHECK_CONSTRAINTS c \
               ON c.CONSTRAINT_SCHEMA = t.CONSTRAINT_SCHEMA AND c.CONSTRAINT_NAME = t.CONSTRAINT_NAME \
             WHERE t.CONSTRAINT_TYPE = 'CHECK' AND t.TABLE_SCHEMA = {d}{}",
            only("t.TABLE_NAME")
        ),
        format!(
            "SELECT EVENT_OBJECT_TABLE, 'tr', TRIGGER_NAME, \
               LOWER(CONCAT(ACTION_TIMING, ' ', EVENT_MANIPULATION)) \
             FROM information_schema.TRIGGERS WHERE EVENT_OBJECT_SCHEMA = {d}{}",
            only("EVENT_OBJECT_TABLE")
        ),
    ]
}

fn sqlite(database: &str, table: Option<&str>) -> Vec<String> {
    let lit = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let db = format!("\"{}\"", database.replace('"', "\"\""));
    let dl = lit(database);
    let of = format!(
        "m.type = 'table' AND m.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'{}",
        table.map_or(String::new(), |t| format!(" AND m.name = {}", lit(t)))
    );
    let columns = format!(
        "(SELECT group_concat(name, ', ') FROM (SELECT coalesce(ii.name, 'expression') AS name \
          FROM pragma_index_info(il.name, {dl}) ii ORDER BY ii.seqno))"
    );
    vec![
        // The key of a rowid table has no index, so it is read from the columns.
        format!(
            "SELECT m.name, 'pk', 'primary key', (SELECT '(' || group_concat(name, ', ') || ')' \
               FROM (SELECT p.name FROM pragma_table_info(m.name, {dl}) p WHERE p.pk > 0 \
                     ORDER BY p.pk)) AS cols \
             FROM {db}.sqlite_master m WHERE {of} AND cols IS NOT NULL"
        ),
        format!(
            "SELECT m.name, CASE WHEN il.origin = 'u' THEN 'uq' WHEN il.\"unique\" THEN 'ui' \
                    ELSE 'ix' END, \
               CASE WHEN il.origin = 'u' THEN 'unique' ELSE il.name END, '(' || {columns} || ')' \
             FROM {db}.sqlite_master m JOIN pragma_index_list(m.name, {dl}) il \
             WHERE {of} AND il.origin <> 'pk'"
        ),
        // A foreign key has no name here: its target names it.
        format!(
            "SELECT name, 'fk', target, '(' || group_concat(col, ', ') || ') REFERENCES ' || target \
                    || coalesce('(' || group_concat(tcol, ', ') || ')', '') \
             FROM (SELECT m.name AS name, f.id AS id, f.\"table\" AS target, f.\"from\" AS col, \
                          f.\"to\" AS tcol \
                   FROM {db}.sqlite_master m JOIN pragma_foreign_key_list(m.name, {dl}) f \
                   WHERE {of} ORDER BY m.name, f.id, f.seq) \
             GROUP BY name, id"
        ),
        // The timing is in the statement's text only, so it is not said.
        format!(
            "SELECT m.tbl_name, 'tr', m.name, '' FROM {db}.sqlite_master m WHERE m.type = 'trigger'{}",
            table.map_or(String::new(), |t| format!(
                " AND m.tbl_name = {} COLLATE NOCASE",
                lit(t)
            ))
        ),
    ]
}

fn mssql(database: &str, schema: &str, table: Option<&str>) -> Vec<String> {
    let db = format!("[{}]", database.replace(']', "]]"));
    let lit = |s: &str| format!("N'{}'", s.replace('\'', "''"));
    let name = |col: &str| format!("CAST({col} AS nvarchar(128))");
    // `t` is the table or the view the part belongs to.
    let of = format!(
        "JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         WHERE t.is_ms_shipped = 0 AND s.name = {}{}",
        lit(schema),
        table.map_or(String::new(), |t| format!(" AND t.name = {}", lit(t)))
    );
    // `STRING_AGG` needs SQL Server 2017.
    let joined = |select: &str, from: &str| {
        format!(
            "STUFF((SELECT N', ' + {select} FROM {from} FOR XML PATH(N''), TYPE)\
             .value(N'.', N'nvarchar(max)'), 1, 2, N'')"
        )
    };
    let keys = joined(
        "c.name",
        &format!(
            "{db}.sys.index_columns ic JOIN {db}.sys.columns c ON c.object_id = ic.object_id \
               AND c.column_id = ic.column_id \
             WHERE ic.object_id = i.object_id AND ic.index_id = i.index_id \
               AND ic.is_included_column = 0 \
             ORDER BY ic.key_ordinal, ic.index_column_id"
        ),
    );
    let ends = |object: &str, column: &str| {
        joined(
            "c.name",
            &format!(
                "{db}.sys.foreign_key_columns k JOIN {db}.sys.columns c ON c.object_id = k.{object} \
                   AND c.column_id = k.{column} \
                 WHERE k.constraint_object_id = fk.object_id ORDER BY k.constraint_column_id"
            ),
        )
    };
    let events = joined(
        "LOWER(e.type_desc)",
        &format!(
            "{db}.sys.trigger_events e WHERE e.object_id = tr.object_id ORDER BY e.type"
        ),
    );
    vec![
        // The key or the unique constraint and the index under it, as two parts.
        format!(
            "SELECT {}, CAST(k.code AS nvarchar(2)), {}, \
                    CAST(CASE WHEN k.code IN (N'ui', N'ix') THEN LOWER(i.type_desc) + N' ' \
                         ELSE N'' END + N'(' + ISNULL({keys}, N'') + N')' AS nvarchar(4000)) \
             FROM {db}.sys.indexes i JOIN {db}.sys.objects t ON t.object_id = i.object_id \
             CROSS APPLY (SELECT CASE WHEN i.is_unique = 1 THEN N'ui' ELSE N'ix' END AS code \
                          UNION ALL SELECT N'pk' WHERE i.is_primary_key = 1 \
                          UNION ALL SELECT N'uq' WHERE i.is_unique_constraint = 1) k \
             {of} AND i.type > 0 AND i.is_hypothetical = 0",
            name("t.name"),
            name("i.name")
        ),
        format!(
            "SELECT {}, N'fk', {}, CAST(N'(' + {} + N') REFERENCES ' + rs.name + N'.' + rt.name \
                    + N'(' + {} + N')' AS nvarchar(4000)) \
             FROM {db}.sys.foreign_keys fk JOIN {db}.sys.objects t ON t.object_id = fk.parent_object_id \
             JOIN {db}.sys.objects rt ON rt.object_id = fk.referenced_object_id \
             JOIN {db}.sys.schemas rs ON rs.schema_id = rt.schema_id {of}",
            name("t.name"),
            name("fk.name"),
            ends("parent_object_id", "parent_column_id"),
            ends("referenced_object_id", "referenced_column_id"),
        ),
        format!(
            "SELECT {}, N'ck', {}, CAST(k.definition AS nvarchar(4000)) \
             FROM {db}.sys.check_constraints k \
             JOIN {db}.sys.objects t ON t.object_id = k.parent_object_id {of}",
            name("t.name"),
            name("k.name")
        ),
        format!(
            "SELECT {}, N'tr', {}, CAST(CASE WHEN tr.is_instead_of_trigger = 1 THEN N'instead of ' \
                    ELSE N'after ' END + ISNULL({events}, N'') AS nvarchar(4000)) \
             FROM {db}.sys.triggers tr JOIN {db}.sys.objects t ON t.object_id = tr.parent_id {of}",
            name("t.name"),
            name("tr.name")
        ),
    ]
}

fn databricks(catalog: &str, schema: &str, table: Option<&str>) -> Vec<String> {
    let is = format!("`{}`.information_schema", catalog.replace('`', "``"));
    let lit = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    vec![format!(
        "SELECT t.table_name, CASE WHEN t.constraint_type = 'PRIMARY KEY' THEN 'pk' ELSE 'fk' END, \
           t.constraint_name, concat('(', array_join(transform(array_sort(collect_list( \
             struct(k.ordinal_position, k.column_name))), x -> x.column_name), ', '), ')') \
         FROM {is}.table_constraints t JOIN {is}.key_column_usage k \
           ON k.constraint_schema = t.constraint_schema AND k.constraint_name = t.constraint_name \
         WHERE t.constraint_type IN ('PRIMARY KEY', 'FOREIGN KEY') AND t.table_schema = {}{} \
         GROUP BY t.table_name, t.constraint_type, t.constraint_name",
        lit(schema),
        table.map_or(String::new(), |t| format!(" AND t.table_name = {}", lit(t)))
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conn::{ConnectionConfig, parse_connection_string};
    use crate::driver::{Connection, connect, create_sqlite_database};
    use crate::model::ObjectKind;

    /// A connection to the server `var` names; `None`, and the test returns, without one.
    fn live(var: &str) -> Option<Box<dyn Connection>> {
        let url = std::env::var(var).ok().filter(|url| !url.is_empty())?;
        Some(connect(&parse_connection_string(&url).unwrap()).unwrap())
    }

    fn run(c: &mut dyn Connection, statements: &[&str]) {
        for sql in statements {
            c.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }

    /// The parts of one table, as `kind name detail` lines.
    fn lines(c: &mut dyn Connection, db: &str, schema: Option<&str>, table: &str) -> Vec<String> {
        let one = c.parts(db, schema, Some(table)).unwrap();
        // The read of the whole schema says the same of this table.
        let all: Vec<_> = c.parts(db, schema, None).unwrap();
        for part in &one {
            assert!(all.contains(part), "{part:?} is not in {all:?}");
        }
        one.iter()
            .map(|(_, p)| format!("{} | {} | {}", p.kind.label(), p.name, p.detail))
            .collect()
    }

    fn kinds(c: &mut dyn Connection, db: &str, schema: Option<&str>) -> Vec<(ObjectKind, String)> {
        let objects = c.objects(db, schema).unwrap();
        objects.into_iter().map(|o| (o.kind, o.name)).collect()
    }

    #[test]
    fn sqlite_parts() {
        let dir = std::env::temp_dir().join(format!("dbx-parts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("parts.db");
        let _ = std::fs::remove_file(&file);
        create_sqlite_database(&file).unwrap();
        let mut cfg = ConnectionConfig::new(DbKind::Sqlite);
        cfg.path = Some(file);
        let mut c = connect(&cfg).unwrap();
        run(
            &mut *c,
            &[
                "CREATE TABLE author (id INTEGER PRIMARY KEY, email TEXT UNIQUE)",
                "CREATE TABLE book (a INT, n INT, title TEXT, \
                 PRIMARY KEY (a, n), FOREIGN KEY (a) REFERENCES author(id))",
                "CREATE INDEX book_title ON book (title, lower(title))",
                "CREATE TRIGGER book_new AFTER INSERT ON book BEGIN SELECT 1; END",
            ],
        );
        assert_eq!(
            lines(&mut *c, "main", None, "book"),
            [
                "primary key | primary key | (a, n)",
                "foreign key | author | (a) REFERENCES author(id)",
                "index | book_title | (title, expression)",
                "trigger | book_new | ",
            ]
        );
        assert_eq!(
            lines(&mut *c, "main", None, "author"),
            [
                "primary key | primary key | (id)",
                "unique constraint | unique | (email)",
            ]
        );
        drop(c);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Needs a server: `DBX_TEST_PG_URL`. Creates and drops the schema `dbx_parts`.
    #[test]
    fn postgres_parts() {
        let Some(mut c) = live("DBX_TEST_PG_URL") else {
            return;
        };
        run(
            &mut *c,
            &[
                "DROP SCHEMA IF EXISTS dbx_parts CASCADE",
                "CREATE SCHEMA dbx_parts",
                "CREATE TYPE dbx_parts.mood AS ENUM ('sad', 'ok')",
                "CREATE TYPE dbx_parts.pair AS (a int, b int)",
                "CREATE DOMAIN dbx_parts.positive AS int CHECK (VALUE > 0)",
                "CREATE TABLE dbx_parts.author (id int CONSTRAINT author_pk PRIMARY KEY)",
                "CREATE TABLE dbx_parts.book (id int CONSTRAINT book_pk PRIMARY KEY, \
                 author int CONSTRAINT book_author REFERENCES dbx_parts.author(id), \
                 price int CONSTRAINT book_price CHECK (price > 0), title text)",
                "CREATE INDEX book_title ON dbx_parts.book (title, lower(title)) WHERE price > 1",
                "CREATE FUNCTION dbx_parts.touch() RETURNS trigger LANGUAGE plpgsql \
                 AS 'BEGIN RETURN NEW; END'",
                "CREATE PROCEDURE dbx_parts.tidy(n int) LANGUAGE sql AS 'SELECT 1'",
                "CREATE TRIGGER book_touch BEFORE INSERT OR UPDATE ON dbx_parts.book \
                 FOR EACH ROW EXECUTE FUNCTION dbx_parts.touch()",
            ],
        );
        assert_eq!(
            lines(&mut *c, "", Some("dbx_parts"), "book"),
            [
                "primary key | book_pk | (id)",
                "foreign key | book_author | (author) REFERENCES dbx_parts.author(id)",
                "check constraint | book_price | ((price > 0))",
                "unique index | book_pk | btree (id)",
                "index | book_title | btree (title, lower(title)) WHERE (price > 1)",
                "trigger | book_touch | before insert, update",
            ]
        );
        let db = c.current_database().unwrap();
        let kinds = kinds(&mut *c, &db, Some("dbx_parts"));
        run(&mut *c, &["DROP SCHEMA dbx_parts CASCADE"]);
        let want = [
            (ObjectKind::Table, "author"),
            (ObjectKind::Table, "book"),
            (ObjectKind::Type, "mood"),
            (ObjectKind::Type, "pair"),
            (ObjectKind::Type, "positive"),
            (ObjectKind::Procedure, "tidy"),
            (ObjectKind::Function, "touch"),
        ];
        assert_eq!(kinds, want.map(|(kind, name)| (kind, name.to_string())));
    }

    /// Needs a server: `DBX_TEST_MYSQL_URL`. Creates and drops the database `dbx_parts`.
    #[test]
    fn mysql_parts() {
        let Some(mut c) = live("DBX_TEST_MYSQL_URL") else {
            return;
        };
        run(
            &mut *c,
            &[
                "DROP DATABASE IF EXISTS dbx_parts",
                "CREATE DATABASE dbx_parts",
                "CREATE TABLE dbx_parts.author (id INT PRIMARY KEY, email VARCHAR(40), \
                 UNIQUE KEY author_email (email))",
                "CREATE TABLE dbx_parts.book (a INT, n INT, price INT, PRIMARY KEY (a, n), \
                 CONSTRAINT book_author FOREIGN KEY (a) REFERENCES author(id), \
                 CONSTRAINT book_price CHECK (price > 0), KEY book_n (n, price))",
                "CREATE TRIGGER dbx_parts.book_new BEFORE INSERT ON dbx_parts.book \
                 FOR EACH ROW SET NEW.price = 1",
                "CREATE PROCEDURE dbx_parts.tidy() SELECT 1",
                "CREATE FUNCTION dbx_parts.one() RETURNS INT DETERMINISTIC RETURN 1",
                "CREATE EVENT dbx_parts.nightly ON SCHEDULE EVERY 1 DAY DO SELECT 1",
            ],
        );
        assert_eq!(
            lines(&mut *c, "dbx_parts", None, "book"),
            [
                "primary key | PRIMARY | (a, n)",
                "foreign key | book_author | (a) REFERENCES author(id)",
                "check constraint | book_price | (`price` > 0)",
                "index | book_n | btree (n, price)",
                "trigger | book_new | before insert",
            ]
        );
        assert_eq!(
            lines(&mut *c, "dbx_parts", None, "author"),
            [
                "primary key | PRIMARY | (id)",
                "unique constraint | author_email | (email)",
                "unique index | author_email | btree (email)",
            ]
        );
        let kinds = kinds(&mut *c, "dbx_parts", None);
        run(&mut *c, &["DROP DATABASE dbx_parts"]);
        for (kind, name) in [
            (ObjectKind::Procedure, "tidy"),
            (ObjectKind::Function, "one"),
            (ObjectKind::Event, "nightly"),
        ] {
            assert!(kinds.contains(&(kind, name.to_string())), "{kinds:?}");
        }
    }

    /// Needs a server: `DBX_TEST_MSSQL_URL`. Creates and drops the database `dbx_parts`.
    #[test]
    fn mssql_parts() {
        let Some(mut c) = live("DBX_TEST_MSSQL_URL") else {
            return;
        };
        run(
            &mut *c,
            &[
                "DROP DATABASE IF EXISTS dbx_parts",
                "CREATE DATABASE dbx_parts",
                "USE dbx_parts",
                "CREATE TABLE dbo.author (id int CONSTRAINT author_pk PRIMARY KEY, \
                 email nvarchar(40) CONSTRAINT author_email UNIQUE)",
                "CREATE TABLE dbo.book (a int CONSTRAINT book_author REFERENCES dbo.author(id), \
                 n int, price int CONSTRAINT book_price CHECK (price > 0), \
                 CONSTRAINT book_pk PRIMARY KEY (n, a))",
                "CREATE INDEX book_n ON dbo.book (price, n) INCLUDE (a)",
                "EXEC('CREATE TRIGGER dbo.book_new ON dbo.book AFTER INSERT, UPDATE AS SELECT 1')",
                "CREATE SYNONYM dbo.livre FOR dbx_parts.dbo.book",
                "EXEC('CREATE PROCEDURE dbo.tidy AS SELECT 1')",
                "EXEC('CREATE FUNCTION dbo.one() RETURNS int AS BEGIN RETURN 1 END')",
                "EXEC('CREATE FUNCTION dbo.rowset() RETURNS TABLE AS RETURN SELECT 1 AS a')",
                "CREATE SEQUENCE dbo.numbers AS int START WITH 1",
                "CREATE TYPE dbo.mail FROM nvarchar(40)",
                "CREATE TYPE dbo.ids AS TABLE (id int)",
            ],
        );
        let book = [
            "primary key | book_pk | (n, a)",
            "foreign key | book_author | (a) REFERENCES dbo.author(id)",
            "check constraint | book_price | ([price]>(0))",
            "unique index | book_pk | clustered (n, a)",
            "index | book_n | nonclustered (price, n)",
            "trigger | book_new | after insert, update",
        ];
        assert_eq!(lines(&mut *c, "dbx_parts", Some("dbo"), "book"), book);
        let through = c.parts("dbx_parts", Some("dbo"), Some("livre")).unwrap();
        assert_eq!(through.len(), book.len(), "a synonym has its target's");
        assert!(through.iter().all(|(table, _)| table == "livre"));
        assert_eq!(
            lines(&mut *c, "dbx_parts", Some("dbo"), "author"),
            [
                "primary key | author_pk | (id)",
                "unique constraint | author_email | (email)",
                "unique index | author_email | nonclustered (email)",
                "unique index | author_pk | clustered (id)",
            ]
        );
        let kinds = kinds(&mut *c, "dbx_parts", Some("dbo"));
        run(&mut *c, &["USE master", "DROP DATABASE dbx_parts"]);
        for (kind, name) in [
            (ObjectKind::Synonym, "livre"),
            (ObjectKind::Procedure, "tidy"),
            (ObjectKind::Function, "one"),
            (ObjectKind::Function, "rowset"),
            (ObjectKind::Sequence, "numbers"),
            (ObjectKind::Type, "mail"),
            (ObjectKind::Type, "ids"),
        ] {
            assert!(kinds.contains(&(kind, name.to_string())), "{kinds:?}");
        }
        assert_eq!(kinds.len(), 9, "{kinds:?}");
    }
}
