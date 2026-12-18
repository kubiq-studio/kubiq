//! The live-server suite of the PostgreSQL driver and of the advanced mode's SQL: catalog reads,
//! the DDL they render, every [`PgChange`] variant, roles, settings, tablespaces, activity and the
//! guarded signal, against a real server.
//!
//! Each test runs only when `DBX_TEST_PG_URL` names a superuser connection
//! (`postgres://postgres:pw@127.0.0.1:5432/postgres?sslmode=disable`). Without it, each test
//! returns at once and passes. Each test works in its own databases and roles, all named
//! `kubiq_live_*`, so the tests run in parallel. Each drops what it made first, so a run that
//! stopped half-way does not break the next one.
//!
//! Two tests need more of the server, and skip that part when it is missing: the tablespace test
//! needs `DBX_TEST_PG_TABLESPACE_DIR` (an empty directory the server's user owns, on the server's
//! machine), and the activity test needs `max_prepared_transactions > 0` for its prepared
//! transaction.

use std::time::Duration;

use crate::conn::{ConnectionConfig, parse_connection_string};
use crate::driver::{Connection, DbError, TableRef, connect};
use crate::pg::TableProps;
use crate::pg::change::{
    ColumnDef, Grantee, IndexDef, PgChange, Render, RoleAttrs, RolePassword, TableTarget,
    batch_is_transactional, render, render_batch,
};
use crate::value::Value;

/// The server under test, or `None` (the test is skipped).
fn server() -> Option<ConnectionConfig> {
    let url = std::env::var("DBX_TEST_PG_URL")
        .ok()
        .filter(|u| !u.is_empty())?;
    Some(parse_connection_string(&url).expect("DBX_TEST_PG_URL is a connection string"))
}

/// `cfg` with another database.
fn on(cfg: &ConnectionConfig, database: &str) -> ConnectionConfig {
    let mut c = cfg.clone();
    c.database = Some(database.into());
    c
}

/// A fresh database named `name`, and a connection to it. A database left by an earlier run is
/// dropped first.
fn fresh_db(
    admin: &mut Box<dyn Connection>,
    cfg: &ConnectionConfig,
    name: &str,
) -> Box<dyn Connection> {
    admin
        .execute(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
        .unwrap();
    admin.execute(&format!("CREATE DATABASE {name}")).unwrap();
    connect(&on(cfg, name)).unwrap()
}

/// Drop the roles an earlier run left, with what they own in `databases`.
fn drop_roles(
    admin: &mut Box<dyn Connection>,
    cfg: &ConnectionConfig,
    roles: &[&str],
    databases: &[&str],
) {
    for db in databases {
        if let Ok(mut c) = connect(&on(cfg, db)) {
            for r in roles {
                let _ = c.execute(&format!("DROP OWNED BY {r} CASCADE"));
            }
        }
    }
    for r in roles {
        let _ = admin.execute(&format!("DROP OWNED BY {r} CASCADE"));
        admin.execute(&format!("DROP ROLE IF EXISTS {r}")).unwrap();
    }
}

fn int(c: &mut Box<dyn Connection>, sql: &str) -> i64 {
    match &c.query(sql, None).unwrap().rows[0][0] {
        Value::Int(i) => *i,
        other => panic!("{sql}: not an integer: {other:?}"),
    }
}

fn text(c: &mut Box<dyn Connection>, sql: &str) -> Option<String> {
    match c
        .query(sql, None)
        .unwrap()
        .rows
        .first()
        .map(|r| r[0].clone())
    {
        Some(Value::Null) | None => None,
        Some(Value::Text(t)) => Some(t),
        Some(other) => Some(format!("{other:?}")),
    }
}

fn version(c: &mut Box<dyn Connection>) -> i64 {
    int(c, "SELECT current_setting('server_version_num')::int")
}

/// A notice sink that drops every notice.
fn quiet() -> crate::driver::NoticeSink {
    std::sync::Arc::new(|_| {})
}

/// Run a batch the way the host does: rendered for running, one transaction when it can be one,
/// else statement by statement.
fn apply(c: &mut Box<dyn Connection>, changes: &[PgChange]) -> Result<(), String> {
    render_batch(changes, Render::Run)?;
    let mut statements = Vec::new();
    for change in changes {
        let one = crate::pg::change::runs_user_text(change);
        statements.extend(render(change, Render::Run)?.into_iter().map(|s| (s, one)));
    }
    let tx = batch_is_transactional(changes);
    if tx {
        c.execute("BEGIN").map_err(|e| e.to_string())?;
    }
    for (s, one) in &statements {
        let done = if *one {
            c.execute_one(s, &crate::model::ExecOptions::default())
        } else {
            c.execute(s)
        };
        if let Err(e) = done {
            if tx {
                let _ = c.execute("ROLLBACK");
            }
            return Err(format!("{s}: {e}"));
        }
    }
    if tx {
        c.execute("COMMIT").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn ok(c: &mut Box<dyn Connection>, changes: &[PgChange]) {
    if let Err(e) = apply(c, changes) {
        panic!("{changes:?}: {e}");
    }
}

fn target(schema: &str, name: &str) -> TableTarget {
    TableTarget {
        schema: schema.into(),
        name: name.into(),
    }
}

fn props(c: &mut Box<dyn Connection>, db: &str, schema: &str, name: &str) -> TableProps {
    c.table_props(&TableRef::new(Some(db), Some(schema), name))
        .unwrap()
        .expect("PostgreSQL has table properties")
}

// ---- table properties and their DDL ------------------------------------------------------------

/// The fixture: every kind of column, constraint, index, grant and relation the property tabs
/// show. `thrice` (a virtual generated column) exists from PostgreSQL 18 only.
fn fixture(c: &mut Box<dyn Connection>, v: i64) {
    let sql = "CREATE SCHEMA app;
        CREATE TABLE app.parent (
          id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
          code text COLLATE \"C\" NOT NULL,
          qty integer DEFAULT 1 CONSTRAINT qty_positive CHECK (qty > 0),
          twice integer GENERATED ALWAYS AS (qty * 2) STORED,
          during tsrange,
          \"Mixed Case\" text,
          CONSTRAINT parent_code_key UNIQUE (code),
          CONSTRAINT parent_no_overlap EXCLUDE USING gist (during WITH &&));
        COMMENT ON TABLE app.parent IS 'the parent''s table';
        COMMENT ON COLUMN app.parent.code IS 'a code';
        COMMENT ON CONSTRAINT qty_positive ON app.parent IS 'positive';
        GRANT SELECT, UPDATE ON app.parent TO kubiq_live_reader;
        GRANT INSERT ON app.parent TO kubiq_live_reader WITH GRANT OPTION;
        GRANT SELECT ON app.parent TO PUBLIC;
        CREATE TABLE app.child (
          id integer GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
          parent_id bigint NOT NULL REFERENCES app.parent (id) ON DELETE CASCADE,
          note text DEFAULT 'none');
        CREATE INDEX child_note_partial ON app.child (note) WHERE note <> 'none';
        CREATE INDEX child_lower_note ON app.child (lower(note) DESC);
        CREATE TABLE app.measure (at date NOT NULL, v integer) PARTITION BY RANGE (at);
        CREATE INDEX measure_v ON app.measure (v);
        CREATE TABLE app.measure_2026 PARTITION OF app.measure
          FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
        CREATE VIEW app.v_parent AS SELECT id, code FROM app.parent WHERE qty > 1;
        COMMENT ON VIEW app.v_parent IS 'big ones';
        CREATE MATERIALIZED VIEW app.mv_parent AS SELECT code, qty FROM app.parent;
        CREATE UNLOGGED TABLE app.scratch (k integer) WITH (fillfactor = 70);
        CREATE TABLE app.\"Ticket Line\" (n serial PRIMARY KEY, big bigserial);
        ALTER SEQUENCE app.\"Ticket Line_big_seq\"
          INCREMENT BY 5 MINVALUE 10 MAXVALUE 900 START WITH 100 RESTART CACHE 3 CYCLE;";
    c.execute(sql).unwrap();
    if v >= 180000 {
        c.execute("ALTER TABLE app.parent ADD COLUMN thrice integer GENERATED ALWAYS AS (qty * 3) VIRTUAL")
            .unwrap();
    }
}

/// The foreign server the foreign table needs, in every database the DDL runs in.
fn fdw(c: &mut Box<dyn Connection>) -> bool {
    if c.execute("CREATE EXTENSION IF NOT EXISTS postgres_fdw")
        .is_err()
    {
        return false;
    }
    c.execute("CREATE SERVER loopback FOREIGN DATA WRAPPER postgres_fdw OPTIONS (dbname 'x')")
        .unwrap();
    true
}

#[test]
fn table_props_read_every_tab_and_the_ddl_runs_again() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let (db, scratch) = ("kubiq_live_props", "kubiq_live_props_scratch");
    let _ = admin.execute(&format!("DROP DATABASE IF EXISTS {scratch} WITH (FORCE)"));
    drop_roles(&mut admin, &cfg, &["kubiq_live_reader"], &[db, scratch]);
    admin.execute("CREATE ROLE kubiq_live_reader").unwrap();
    let mut c = fresh_db(&mut admin, &cfg, db);
    let v = version(&mut c);
    fixture(&mut c, v);
    let has_fdw = fdw(&mut c);
    if has_fdw {
        c.execute(
            "CREATE FOREIGN TABLE app.remote (id integer OPTIONS (column_name 'rid'), name text) \
             SERVER loopback OPTIONS (schema_name 'public', table_name 'r')",
        )
        .unwrap();
    }

    // general, columns, constraints, indexes, privileges
    let p = props(&mut c, db, "app", "parent");
    assert_eq!(p.general.relkind, 'r');
    assert_eq!(p.general.comment.as_deref(), Some("the parent's table"));
    assert!(p.general.roles.iter().any(|r| r == "kubiq_live_reader"));
    assert!(p.general.tablespaces.iter().any(|t| t == "pg_default"));
    let col = |name: &str| p.columns.iter().find(|c| c.name == name).unwrap().clone();
    let id = col("id");
    assert_eq!(
        (
            id.data_type.as_str(),
            id.identity,
            id.primary_key,
            id.not_null
        ),
        ("bigint", Some('a'), true, true)
    );
    let code = col("code");
    assert_eq!(code.collation.as_deref(), Some("pg_catalog.\"C\""));
    assert_eq!(code.comment.as_deref(), Some("a code"));
    assert_eq!(col("qty").default.as_deref(), Some("1"));
    let twice = col("twice");
    assert!(twice.generated && !twice.generated_virtual);
    assert_eq!(twice.default.as_deref(), Some("(qty * 2)"));
    let meta = c
        .columns(&TableRef::new(Some(db), Some("app"), "parent"))
        .unwrap();
    let computed = |name: &str| meta.iter().find(|m| m.name == name).unwrap().computed;
    assert!(computed("twice") && !computed("qty"));
    if v >= 180000 {
        let thrice = col("thrice");
        assert!(thrice.generated && thrice.generated_virtual);
        assert!(computed("thrice"));
    }
    let kinds: Vec<(char, &str)> = p
        .constraints
        .iter()
        .map(|k| (k.kind, k.name.as_str()))
        .collect();
    for want in [
        ('p', "parent_pkey"),
        ('u', "parent_code_key"),
        ('c', "qty_positive"),
        ('x', "parent_no_overlap"),
    ] {
        assert!(kinds.contains(&want), "{want:?} in {kinds:?}");
    }
    let check = p
        .constraints
        .iter()
        .find(|k| k.name == "qty_positive")
        .unwrap();
    assert_eq!(check.definition, "CHECK (qty > 0)");
    assert_eq!(check.comment.as_deref(), Some("positive"));
    assert!(p.indexes.iter().any(|i| i.primary && i.constraint));
    assert!(p.indexes.iter().any(|i| i.method == "gist" && i.constraint));
    let reader = p
        .privileges
        .iter()
        .find(|g| g.grantee == "kubiq_live_reader")
        .unwrap();
    assert_eq!(reader.privileges, ["SELECT", "INSERT", "UPDATE"]);
    assert_eq!(reader.grantable, ["INSERT"]);
    assert!(
        p.privileges
            .iter()
            .any(|g| g.grantee == "PUBLIC" && g.privileges == ["SELECT"])
    );
    assert!(p.statistics.iter().any(|s| s.label == "Total size"));
    for want in [
        "GENERATED ALWAYS AS IDENTITY",
        "COLLATE pg_catalog.\"C\"",
        "GENERATED ALWAYS AS ((qty * 2)) STORED",
        "\"Mixed Case\" text",
        "COMMENT ON CONSTRAINT qty_positive ON app.parent IS 'positive';",
        "GRANT SELECT, UPDATE ON TABLE app.parent TO kubiq_live_reader;",
        "GRANT INSERT ON TABLE app.parent TO kubiq_live_reader WITH GRANT OPTION;",
        "GRANT SELECT ON TABLE app.parent TO PUBLIC;",
    ] {
        assert!(p.ddl.contains(want), "{want} in\n{}", p.ddl);
    }

    let child = props(&mut c, db, "app", "child");
    let fk = child.constraints.iter().find(|k| k.kind == 'f').unwrap();
    assert_eq!(
        fk.definition,
        "FOREIGN KEY (parent_id) REFERENCES app.parent(id) ON DELETE CASCADE"
    );
    assert_eq!(child.columns[0].identity, Some('d'));
    let partial = child
        .indexes
        .iter()
        .find(|i| i.name == "child_note_partial")
        .unwrap();
    assert!(partial.definition.contains("WHERE (note <> 'none'::text)") && !partial.constraint);
    assert!(
        child
            .indexes
            .iter()
            .any(|i| i.definition.contains("lower(note) DESC"))
    );

    let measure = props(&mut c, db, "app", "measure");
    assert_eq!(measure.general.relkind, 'p');
    assert_eq!(measure.general.partition_key.as_deref(), Some("RANGE (at)"));
    let part = props(&mut c, db, "app", "measure_2026");
    assert_eq!(part.general.inherits, ["app.measure"]);
    assert_eq!(
        part.general.partition_bound.as_deref(),
        Some("FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')")
    );
    let view = props(&mut c, db, "app", "v_parent");
    assert_eq!(view.general.relkind, 'v');
    assert!(
        view.general
            .view_definition
            .as_deref()
            .unwrap()
            .contains("qty > 1")
    );
    let mv = props(&mut c, db, "app", "mv_parent");
    assert_eq!(mv.general.relkind, 'm');
    let unlogged = props(&mut c, db, "app", "scratch");
    assert_eq!(unlogged.general.persistence, 'u');
    assert_eq!(unlogged.general.options, ["fillfactor=70"]);
    assert!(matches!(
        c.table_props(&TableRef::new(Some(db), Some("app"), "ghost")),
        Err(DbError::NotFound(_))
    ));

    // the DDL of every relation, run again in an empty database, makes the same relations
    let mut names = vec![
        "parent",
        "child",
        "measure",
        "measure_2026",
        "v_parent",
        "mv_parent",
        "scratch",
        "Ticket Line",
    ];
    if has_fdw {
        let remote = props(&mut c, db, "app", "remote");
        assert_eq!(remote.general.foreign_server.as_deref(), Some("loopback"));
        assert_eq!(
            remote.general.foreign_options,
            ["schema_name=public", "table_name=r"]
        );
        assert_eq!(remote.columns[0].fdw_options, ["column_name=rid"]);
        names.push("remote");
    }
    let serial = props(&mut c, db, "app", "Ticket Line");
    let seq = serial.columns[0].owned_sequence.as_ref().unwrap();
    assert_eq!(seq.name, "app.\"Ticket Line_n_seq\"");
    assert_eq!(seq.data_type, "integer");
    assert_eq!((seq.start, seq.increment, seq.max), (1, 1, i32::MAX as i64));
    assert!(
        serial
            .ddl
            .contains("CREATE SEQUENCE app.\"Ticket Line_n_seq\"\n    AS integer")
    );
    let before: Vec<TableProps> = names.iter().map(|n| props(&mut c, db, "app", n)).collect();
    let mut s = fresh_db(&mut admin, &cfg, scratch);
    s.execute("CREATE SCHEMA app").unwrap();
    if has_fdw {
        assert!(fdw(&mut s));
    }
    for p in &before {
        if let Err(e) = s.execute(&p.ddl) {
            panic!("the DDL of {} does not run: {e}\n{}", p.general.name, p.ddl);
        }
    }
    for (name, was) in names.iter().zip(&before) {
        let now = props(&mut s, scratch, "app", name);
        assert_eq!(now.columns, was.columns, "{name} columns");
        let defs = |p: &TableProps| -> Vec<(String, String, Option<String>)> {
            p.constraints
                .iter()
                .map(|k| (k.name.clone(), k.definition.clone(), k.comment.clone()))
                .collect()
        };
        assert_eq!(defs(&now), defs(was), "{name} constraints");
        let idx = |p: &TableProps| -> Vec<String> {
            p.indexes.iter().map(|i| i.definition.clone()).collect()
        };
        assert_eq!(idx(&now), idx(was), "{name} indexes");
        assert_eq!(now.privileges, was.privileges, "{name} privileges");
        assert_eq!(now.general.comment, was.general.comment, "{name} comment");
        assert_eq!(
            now.general.partition_key, was.general.partition_key,
            "{name} key"
        );
        assert_eq!(
            now.general.partition_bound, was.general.partition_bound,
            "{name} bound"
        );
        assert_eq!(
            now.general.persistence, was.general.persistence,
            "{name} persistence"
        );
        assert_eq!(now.general.options, was.general.options, "{name} options");
        assert_eq!(now.ddl, was.ddl, "{name} DDL");
    }
    drop(s);
    drop(c);
    admin
        .execute(&format!("DROP DATABASE {scratch} WITH (FORCE)"))
        .unwrap();
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
    admin.execute("DROP ROLE kubiq_live_reader").unwrap();
}

// ---- the change batch --------------------------------------------------------------------------

#[test]
fn every_table_change_applies() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let db = "kubiq_live_changes";
    drop_roles(
        &mut admin,
        &cfg,
        &["kubiq_live_owner", "kubiq_live_grantee"],
        &[db],
    );
    admin.execute("CREATE ROLE kubiq_live_owner").unwrap();
    admin.execute("CREATE ROLE kubiq_live_grantee").unwrap();
    let mut c = fresh_db(&mut admin, &cfg, db);
    c.execute(
        "CREATE SCHEMA s; CREATE TABLE s.t (id integer PRIMARY KEY, amount text); \
         INSERT INTO s.t VALUES (1, '12'), (2, '30')",
    )
    .unwrap();
    let t = target("s", "t");
    ok(
        &mut c,
        &[PgChange::RenameTable {
            table: t.clone(),
            to: "Orders".into(),
        }],
    );
    let t = target("s", "Orders");
    ok(
        &mut c,
        &[
            PgChange::SetOwner {
                table: t.clone(),
                owner: "kubiq_live_owner".into(),
            },
            PgChange::SetTableComment {
                table: t.clone(),
                comment: Some("it's here".into()),
            },
            PgChange::AddColumn {
                table: t.clone(),
                column: ColumnDef {
                    name: "Note".into(),
                    data_type: "varchar(20)".into(),
                    not_null: true,
                    default: Some("'n/a'".into()),
                    comment: Some("a note".into()),
                },
            },
            PgChange::RenameColumn {
                table: t.clone(),
                from: "amount".into(),
                to: "qty".into(),
            },
            PgChange::SetColumnType {
                table: t.clone(),
                name: "qty".into(),
                data_type: "integer".into(),
                using: Some("qty::integer".into()),
            },
            PgChange::SetColumnDefault {
                table: t.clone(),
                name: "qty".into(),
                default: Some("0".into()),
            },
            PgChange::SetNotNull {
                table: t.clone(),
                name: "qty".into(),
                not_null: true,
            },
            PgChange::SetColumnComment {
                table: t.clone(),
                name: "qty".into(),
                comment: Some("how many".into()),
            },
            PgChange::AddConstraint {
                table: t.clone(),
                name: Some("qty_small".into()),
                definition: "CHECK (qty < 100)".into(),
            },
            PgChange::CreateIndex {
                table: t.clone(),
                index: IndexDef {
                    name: Some("orders_note".into()),
                    unique: false,
                    method: Some("btree".into()),
                    columns: vec!["Note DESC".into(), "(lower(\"Note\"))".into()],
                    predicate: Some("qty > 0".into()),
                    concurrently: false,
                },
            },
            PgChange::Grant {
                table: t.clone(),
                grantee: Grantee::Role("kubiq_live_grantee".into()),
                privileges: vec!["SELECT".into(), "UPDATE".into()],
                with_grant: true,
            },
            PgChange::Grant {
                table: t.clone(),
                grantee: Grantee::Public,
                privileges: vec!["ALL".into()],
                with_grant: false,
            },
            PgChange::Revoke {
                table: t.clone(),
                grantee: Grantee::Public,
                privileges: vec!["DELETE".into(), "TRUNCATE".into()],
            },
        ],
    );
    let p = props(&mut c, db, "s", "Orders");
    assert_eq!(p.general.owner, "kubiq_live_owner");
    assert_eq!(p.general.comment.as_deref(), Some("it's here"));
    let note = p.columns.iter().find(|c| c.name == "Note").unwrap();
    assert_eq!(
        (
            note.data_type.as_str(),
            note.not_null,
            note.default.as_deref(),
            note.comment.as_deref()
        ),
        (
            "character varying(20)",
            true,
            Some("'n/a'::character varying"),
            Some("a note")
        )
    );
    let qty = p.columns.iter().find(|c| c.name == "qty").unwrap();
    assert_eq!(
        (qty.data_type.as_str(), qty.not_null, qty.default.as_deref()),
        ("integer", true, Some("0"))
    );
    assert_eq!(int(&mut c, "SELECT sum(qty)::int FROM s.\"Orders\""), 42);
    assert!(p.constraints.iter().any(|k| k.name == "qty_small"));
    let idx = p.indexes.iter().find(|i| i.name == "orders_note").unwrap();
    assert!(
        idx.definition
            .contains("(\"Note\" DESC, lower((\"Note\")::text)) WHERE (qty > 0)"),
        "{}",
        idx.definition
    );
    let g = p
        .privileges
        .iter()
        .find(|g| g.grantee == "kubiq_live_grantee")
        .unwrap();
    assert_eq!(
        (g.privileges.clone(), g.grantable.clone()),
        (
            vec!["SELECT".to_string(), "UPDATE".into()],
            vec!["SELECT".to_string(), "UPDATE".into()]
        )
    );
    let public = p.privileges.iter().find(|g| g.grantee == "PUBLIC").unwrap();
    assert!(
        !public
            .privileges
            .iter()
            .any(|k| k == "DELETE" || k == "TRUNCATE")
    );
    assert!(public.privileges.iter().any(|k| k == "INSERT"));

    // a failure rolls the whole batch back
    let failed = apply(
        &mut c,
        &[
            PgChange::SetTableComment {
                table: t.clone(),
                comment: None,
            },
            PgChange::DropColumn {
                table: t.clone(),
                name: "ghost".into(),
                cascade: false,
            },
        ],
    );
    assert!(failed.is_err());
    assert_eq!(
        props(&mut c, db, "s", "Orders").general.comment.as_deref(),
        Some("it's here")
    );

    ok(
        &mut c,
        &[
            PgChange::DropIndex {
                schema: "s".into(),
                name: "orders_note".into(),
                concurrently: false,
            },
            PgChange::DropConstraint {
                table: t.clone(),
                name: "qty_small".into(),
                cascade: false,
            },
            PgChange::DropColumn {
                table: t.clone(),
                name: "Note".into(),
                cascade: true,
            },
            PgChange::SetColumnDefault {
                table: t.clone(),
                name: "qty".into(),
                default: None,
            },
            PgChange::SetNotNull {
                table: t.clone(),
                name: "qty".into(),
                not_null: false,
            },
            PgChange::SetColumnComment {
                table: t.clone(),
                name: "qty".into(),
                comment: None,
            },
            PgChange::SetTableComment {
                table: t.clone(),
                comment: None,
            },
        ],
    );
    let p = props(&mut c, db, "s", "Orders");
    assert!(p.indexes.iter().all(|i| i.name != "orders_note"));
    assert!(p.constraints.iter().all(|k| k.name != "qty_small"));
    assert!(p.columns.iter().all(|c| c.name != "Note"));
    let qty = p.columns.iter().find(|c| c.name == "qty").unwrap();
    assert!(!qty.not_null && qty.default.is_none() && qty.comment.is_none());
    assert!(p.general.comment.is_none());

    // CONCURRENTLY runs alone, outside a transaction
    let concurrent = PgChange::CreateIndex {
        table: t.clone(),
        index: IndexDef {
            name: Some("orders_qty".into()),
            unique: true,
            method: None,
            columns: vec!["qty".into()],
            predicate: None,
            concurrently: true,
        },
    };
    assert!(
        apply(
            &mut c,
            &[
                concurrent.clone(),
                PgChange::SetTableComment {
                    table: t.clone(),
                    comment: None
                }
            ]
        )
        .is_err()
    );
    ok(&mut c, std::slice::from_ref(&concurrent));
    assert!(
        props(&mut c, db, "s", "Orders")
            .indexes
            .iter()
            .any(|i| i.name == "orders_qty" && i.unique && i.valid)
    );
    ok(
        &mut c,
        &[PgChange::DropIndex {
            schema: "s".into(),
            name: "orders_qty".into(),
            concurrently: true,
        }],
    );
    assert!(
        props(&mut c, db, "s", "Orders")
            .indexes
            .iter()
            .all(|i| i.name != "orders_qty")
    );

    drop(c);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
    admin
        .execute("DROP ROLE kubiq_live_owner, kubiq_live_grantee")
        .unwrap();
}

#[test]
fn role_changes_apply_and_read_back() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let db = "kubiq_live_roles";
    let roles = [
        "kubiq_live_login",
        "kubiq_live_renamed",
        "kubiq_live_group",
        "kubiq_live_granter",
    ];
    drop_roles(&mut admin, &cfg, &roles, &[db]);
    let mut c = fresh_db(&mut admin, &cfg, db);
    let v = version(&mut c);

    // a role with a password: the SCRAM verifier the host renders lets it log in
    let password = "s3cret 'quoted' ünï";
    ok(
        &mut c,
        &[PgChange::CreateRole {
            name: "kubiq_live_login".into(),
            attrs: RoleAttrs {
                login: Some(true),
                createdb: Some(true),
                connection_limit: Some(5),
                valid_until: Some(Some("2100-01-01".into())),
                password: Some(RolePassword(password.into())),
                ..RoleAttrs::default()
            },
        }],
    );
    assert!(
        text(
            &mut c,
            "SELECT rolpassword FROM pg_authid WHERE rolname = 'kubiq_live_login'"
        )
        .unwrap()
        .starts_with("SCRAM-SHA-256$4096:")
    );
    let mut as_role = on(&cfg, db);
    as_role.user = Some("kubiq_live_login".into());
    as_role.password = Some(password.into());
    let mut login = connect(&as_role).expect("the new role logs in with its password");
    assert_eq!(
        text(&mut login, "SELECT current_user::text").as_deref(),
        Some("kubiq_live_login")
    );
    drop(login);
    let mut wrong = as_role.clone();
    wrong.password = Some("not it".into());
    assert!(matches!(connect(&wrong), Err(DbError::Connect(_))));

    ok(
        &mut c,
        &[PgChange::AlterRole {
            name: "kubiq_live_login".into(),
            attrs: RoleAttrs {
                createdb: Some(false),
                connection_limit: Some(-1),
                valid_until: Some(None),
                password: Some(RolePassword("second".into())),
                ..RoleAttrs::default()
            },
        }],
    );
    assert!(connect(&as_role).is_err());
    as_role.password = Some("second".into());
    connect(&as_role).expect("the changed password logs in");

    // memberships, a comment, per-role and per-database parameters
    ok(
        &mut c,
        &[
            PgChange::CreateRole {
                name: "kubiq_live_group".into(),
                attrs: RoleAttrs::default(),
            },
            PgChange::CreateRole {
                name: "kubiq_live_granter".into(),
                attrs: RoleAttrs {
                    createrole: Some(true),
                    ..RoleAttrs::default()
                },
            },
            PgChange::GrantMembership {
                role: "kubiq_live_group".into(),
                member: "kubiq_live_login".into(),
                admin: true,
            },
            PgChange::GrantMembership {
                role: "kubiq_live_group".into(),
                member: "kubiq_live_granter".into(),
                admin: true,
            },
            PgChange::SetRoleComment {
                name: "kubiq_live_login".into(),
                comment: Some("Ada's login".into()),
            },
            PgChange::SetRoleParameter {
                role: "kubiq_live_login".into(),
                name: "search_path".into(),
                value: Some("\"$user\", public, \"My Schema\"".into()),
                database: Some(db.into()),
            },
            PgChange::SetRoleParameter {
                role: "kubiq_live_login".into(),
                name: "work_mem".into(),
                value: Some("8MB".into()),
                database: None,
            },
        ],
    );
    if v >= 160000 {
        // a second grant of the same membership, by another grantor
        let mut granter = on(&cfg, db);
        granter.user = Some("kubiq_live_granter".into());
        c.execute("ALTER ROLE kubiq_live_granter LOGIN PASSWORD 'g'")
            .unwrap();
        granter.password = Some("g".into());
        let mut g = connect(&granter).unwrap();
        g.execute("GRANT kubiq_live_group TO kubiq_live_login")
            .unwrap();
    }
    let all = c.roles().unwrap().unwrap();
    let role = |name: &str| all.iter().find(|r| r.name == name).unwrap().clone();
    let r = role("kubiq_live_login");
    assert!(r.login && !r.createdb && !r.superuser);
    assert_eq!(r.connection_limit, -1);
    assert_eq!(r.valid_until.as_deref(), Some("infinity"));
    assert!(!r.expired);
    assert_eq!(r.comment.as_deref(), Some("Ada's login"));
    assert_eq!(r.parameters, ["work_mem=8MB"]);
    assert_eq!(r.db_parameters.len(), 1);
    assert_eq!(r.db_parameters[0].database, db);
    let stored = r.db_parameters[0].setting.clone();
    assert_eq!(stored, "search_path=\"$user\", public, \"My Schema\"");
    let m = r
        .member_of
        .iter()
        .find(|m| m.role == "kubiq_live_group")
        .unwrap();
    assert!(m.admin);
    let me = text(&mut c, "SELECT current_user::text").unwrap();
    if v >= 160000 {
        // in name order
        let mut want = vec![me.clone(), "kubiq_live_granter".to_string()];
        want.sort();
        assert_eq!(m.grantors, want);
        assert_eq!(m.admin_grantors, std::slice::from_ref(&me));
    } else {
        assert!(m.grantors.is_empty());
    }
    assert!(
        role("kubiq_live_group")
            .members
            .contains(&"kubiq_live_login".to_string())
    );

    // the stored search_path, written back as read, stays the same
    let (_, value) = stored.split_once('=').unwrap();
    ok(
        &mut c,
        &[PgChange::SetRoleParameter {
            role: "kubiq_live_login".into(),
            name: "search_path".into(),
            value: Some(value.into()),
            database: Some(db.into()),
        }],
    );
    let r = c
        .roles()
        .unwrap()
        .unwrap()
        .into_iter()
        .find(|r| r.name == "kubiq_live_login")
        .unwrap();
    assert_eq!(r.db_parameters[0].setting, stored);
    // and a session of that role in that database gets it
    let mut login = connect(&as_role).unwrap();
    assert_eq!(
        text(&mut login, "SHOW search_path").as_deref(),
        Some("\"$user\", public, \"My Schema\"")
    );
    assert_eq!(text(&mut login, "SHOW work_mem").as_deref(), Some("8MB"));
    drop(login);

    // revokes: the admin option, then every grant of the membership
    let grantors = m.admin_grantors.clone();
    ok(
        &mut c,
        &[PgChange::RevokeAdminOption {
            role: "kubiq_live_group".into(),
            member: "kubiq_live_login".into(),
            grantors,
        }],
    );
    let r = c
        .roles()
        .unwrap()
        .unwrap()
        .into_iter()
        .find(|r| r.name == "kubiq_live_login")
        .unwrap();
    let m = r
        .member_of
        .iter()
        .find(|m| m.role == "kubiq_live_group")
        .unwrap()
        .clone();
    assert!(!m.admin);
    ok(
        &mut c,
        &[
            PgChange::RevokeMembership {
                role: "kubiq_live_group".into(),
                member: "kubiq_live_login".into(),
                grantors: m.grantors.clone(),
            },
            PgChange::SetRoleParameter {
                role: "kubiq_live_login".into(),
                name: "search_path".into(),
                value: None,
                database: Some(db.into()),
            },
            PgChange::SetRoleParameter {
                role: "kubiq_live_login".into(),
                name: "work_mem".into(),
                value: None,
                database: None,
            },
            PgChange::SetRoleComment {
                name: "kubiq_live_login".into(),
                comment: None,
            },
            PgChange::RenameRole {
                from: "kubiq_live_login".into(),
                to: "kubiq_live_renamed".into(),
            },
        ],
    );
    let all = c.roles().unwrap().unwrap();
    let r = all.iter().find(|r| r.name == "kubiq_live_renamed").unwrap();
    assert!(r.member_of.is_empty() && r.parameters.is_empty() && r.db_parameters.is_empty());
    assert!(r.comment.is_none());
    assert!(all.iter().any(|r| r.builtin && r.name.starts_with("pg_")));

    ok(
        &mut c,
        &[
            PgChange::DropRole {
                name: "kubiq_live_renamed".into(),
            },
            PgChange::DropRole {
                name: "kubiq_live_group".into(),
            },
            PgChange::DropRole {
                name: "kubiq_live_granter".into(),
            },
        ],
    );
    drop(c);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
}

#[test]
fn tablespace_changes_run_alone() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let db = "kubiq_live_tablespaces";
    let _ = admin.execute("DROP TABLESPACE IF EXISTS kubiq_live_ts_renamed");
    let _ = admin.execute("DROP TABLESPACE IF EXISTS kubiq_live_ts");
    drop_roles(&mut admin, &cfg, &["kubiq_live_ts_owner"], &[db]);
    admin.execute("CREATE ROLE kubiq_live_ts_owner").unwrap();
    let mut c = fresh_db(&mut admin, &cfg, db);

    let listed = c.tablespaces().unwrap().unwrap();
    let default = listed
        .tablespaces
        .iter()
        .find(|t| t.name == "pg_default")
        .unwrap();
    assert!(default.builtin && default.size_bytes.is_some());
    assert!(listed.roles.iter().any(|r| r == "kubiq_live_ts_owner"));

    let Some(dir) = std::env::var("DBX_TEST_PG_TABLESPACE_DIR")
        .ok()
        .filter(|d| !d.is_empty())
    else {
        eprintln!("DBX_TEST_PG_TABLESPACE_DIR is not set: the tablespace changes are skipped");
        drop(c);
        admin
            .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
            .unwrap();
        admin.execute("DROP ROLE kubiq_live_ts_owner").unwrap();
        return;
    };
    let create = PgChange::CreateTablespace {
        name: "kubiq_live_ts".into(),
        owner: Some("kubiq_live_ts_owner".into()),
        location: dir.clone(),
        options: vec!["seq_page_cost=1.5".into(), "random_page_cost = 2".into()],
    };
    // not in a batch with anything else
    assert!(
        apply(
            &mut c,
            &[
                create.clone(),
                PgChange::SetTablespaceComment {
                    name: "x".into(),
                    comment: None
                }
            ]
        )
        .is_err()
    );
    ok(&mut c, std::slice::from_ref(&create));
    ok(
        &mut c,
        &[
            PgChange::SetTablespaceComment {
                name: "kubiq_live_ts".into(),
                comment: Some("fast disk".into()),
            },
            PgChange::RenameTablespace {
                from: "kubiq_live_ts".into(),
                to: "kubiq_live_ts_renamed".into(),
            },
            PgChange::SetTablespaceOwner {
                name: "kubiq_live_ts_renamed".into(),
                owner: cfg.user.clone().unwrap_or("postgres".into()),
            },
        ],
    );
    let listed = c.tablespaces().unwrap().unwrap();
    let ts = listed
        .tablespaces
        .iter()
        .find(|t| t.name == "kubiq_live_ts_renamed")
        .unwrap();
    assert_eq!(ts.location, dir);
    assert_eq!(ts.options, ["seq_page_cost=1.5", "random_page_cost=2"]);
    assert_eq!(ts.comment.as_deref(), Some("fast disk"));
    assert!(!ts.builtin && ts.size_bytes.is_some());

    // a table moves in and out
    c.execute("CREATE TABLE t (id integer)").unwrap();
    let t = target("public", "t");
    ok(
        &mut c,
        &[PgChange::SetTablespace {
            table: t.clone(),
            tablespace: Some("kubiq_live_ts_renamed".into()),
        }],
    );
    assert_eq!(
        props(&mut c, db, "public", "t")
            .general
            .tablespace
            .as_deref(),
        Some("kubiq_live_ts_renamed")
    );
    ok(
        &mut c,
        &[PgChange::SetTablespace {
            table: t,
            tablespace: None,
        }],
    );
    assert_eq!(props(&mut c, db, "public", "t").general.tablespace, None);

    ok(
        &mut c,
        &[PgChange::DropTablespace {
            name: "kubiq_live_ts_renamed".into(),
        }],
    );
    assert!(
        c.tablespaces()
            .unwrap()
            .unwrap()
            .tablespaces
            .iter()
            .all(|t| !t.name.starts_with("kubiq_live"))
    );
    drop(c);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
    admin.execute("DROP ROLE kubiq_live_ts_owner").unwrap();
}

#[test]
fn settings_read() {
    let Some(cfg) = server() else { return };
    let mut c = connect(&cfg).unwrap();
    let all = c.settings().unwrap().unwrap();
    assert!(all.len() > 200);
    let wm = all.iter().find(|s| s.name == "work_mem").unwrap();
    assert_eq!(wm.unit.as_deref(), Some("kB"));
    assert_eq!(wm.context, "user");
    let sp = all.iter().find(|s| s.name == "search_path").unwrap();
    assert!(sp.setting.contains("$user"));
    assert!(
        all.iter()
            .any(|s| s.name == "max_connections" && s.context == "postmaster")
    );
}

// ---- what-if indexes (HypoPG) -------------------------------------------------------------------

/// A hypothetical index changes the plan, leaves nothing behind, and needs the extension. The
/// HypoPG part is skipped when the server has no `hypopg` package.
#[test]
fn a_hypothetical_index_changes_the_plan_and_leaves_nothing() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let mut c = fresh_db(&mut admin, &cfg, "kubiq_live_hypo");
    c.execute("CREATE TABLE t (id int, v int)").unwrap();
    c.execute("INSERT INTO t SELECT g, g % 1000 FROM generate_series(1, 50000) g")
        .unwrap();
    c.execute("ANALYZE t").unwrap();
    let sql = "SELECT * FROM t WHERE v = 5";
    let index = "CREATE INDEX ON public.t (v);";
    let opts = crate::plan::ExplainOptions::default();
    let missing = c.explain_hypothetical(sql, index, &opts);
    assert!(
        matches!(&missing, Err(DbError::Query(m)) if m.contains("HypoPG is not installed")),
        "{missing:?}"
    );
    if c.execute("CREATE EXTENSION hypopg").is_err() {
        eprintln!("skipped: the server has no hypopg package");
        return;
    }
    let before = c.explain_with(sql, &opts).unwrap();
    assert!(before.raw.contains("Seq Scan"), "{}", before.raw);
    let after = c.explain_hypothetical(sql, index, &opts).unwrap();
    assert!(after.raw.contains("btree_t_v"), "{}", after.raw);
    assert_eq!(
        int(&mut c, "SELECT count(*) FROM hypopg_list_indexes"),
        0,
        "the reset dropped the index"
    );
    assert_eq!(
        int(
            &mut c,
            "SELECT count(*) FROM pg_indexes WHERE tablename = 't'"
        ),
        0
    );
    // the session is clean and usable: a plain plan is the old one again
    assert!(c.explain_with(sql, &opts).unwrap().raw.contains("Seq Scan"));
    // anything but one CREATE INDEX is refused before the server sees it
    for bad in ["DROP TABLE t", "CREATE INDEX ON t (v); DROP TABLE t"] {
        assert!(c.explain_hypothetical(sql, bad, &opts).is_err(), "{bad}");
    }
    assert_eq!(int(&mut c, "SELECT count(*) FROM t"), 50000);
    // a read-only connection runs it too: HypoPG writes backend memory only
    let mut ro_cfg = on(&cfg, "kubiq_live_hypo");
    ro_cfg.read_only = true;
    let mut ro = connect(&ro_cfg).unwrap();
    assert!(
        ro.explain_hypothetical(sql, index, &opts)
            .unwrap()
            .raw
            .contains("btree_t_v")
    );
    drop(ro);
    drop(c);
    admin
        .execute("DROP DATABASE IF EXISTS kubiq_live_hypo WITH (FORCE)")
        .unwrap();
}

/// A Try drops only its own index, also when its plan fails after the index was made. The user's
/// own hypothetical index on the session stays. A `$n` statement gets a generic plan.
#[test]
fn a_failed_hypothetical_plan_drops_only_its_own_index() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let mut c = fresh_db(&mut admin, &cfg, "kubiq_live_hypo_fail");
    if c.execute("CREATE EXTENSION hypopg").is_err() {
        eprintln!("skipped: the server has no hypopg package");
        drop(c);
        let _ = admin.execute("DROP DATABASE IF EXISTS kubiq_live_hypo_fail WITH (FORCE)");
        return;
    }
    c.execute("CREATE TABLE t (id int, v int)").unwrap();
    // planning folds an IMMUTABLE call on constants: the EXPLAIN fails, the prepare does not
    c.execute(
        "CREATE FUNCTION boom() RETURNS int IMMUTABLE LANGUAGE plpgsql \
         AS $$ BEGIN RAISE EXCEPTION 'boom'; END $$",
    )
    .unwrap();
    let opts = crate::plan::ExplainOptions::default();
    let index = "CREATE INDEX ON public.t (v)";
    let listed = "SELECT count(*) FROM hypopg_list_indexes";
    assert_eq!(
        int(
            &mut c,
            "SELECT count(*) FROM hypopg_create_index('CREATE INDEX ON t (id)')"
        ),
        1
    );
    let failed = c.explain_hypothetical("SELECT * FROM t WHERE v = boom()", index, &opts);
    assert!(
        matches!(&failed, Err(e) if e.to_string().contains("boom")),
        "{failed:?}"
    );
    assert_eq!(
        int(&mut c, listed),
        1,
        "the Try's index went, the user's stayed"
    );
    c.explain_hypothetical("SELECT * FROM t WHERE v = 5", index, &opts)
        .unwrap();
    assert_eq!(
        int(&mut c, listed),
        1,
        "a good Try leaves the user's index too"
    );
    let generic = c.explain_hypothetical("SELECT * FROM t WHERE v = $1", index, &opts);
    let pg16 = int(&mut c, "SELECT current_setting('server_version_num')::int") >= 160_000;
    if pg16 {
        assert!(generic.is_ok(), "{generic:?}");
    } else {
        assert!(
            matches!(&generic, Err(e) if e.to_string().contains("generic")),
            "{generic:?}"
        );
    }
    assert_eq!(int(&mut c, listed), 1);
    drop(c);
    admin
        .execute("DROP DATABASE IF EXISTS kubiq_live_hypo_fail WITH (FORCE)")
        .unwrap();
}

// ---- activity and the guarded signal -----------------------------------------------------------

#[test]
fn activity_reads_and_the_signal_is_guarded() {
    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let db = "kubiq_live_activity";
    // a prepared transaction an earlier run left: it can only end in its own database
    if let Ok(mut left) = connect(&on(&cfg, db)) {
        let _ = left.execute("ROLLBACK PREPARED 'kubiq_live_gid'");
    }
    drop_roles(&mut admin, &cfg, &["kubiq_live_secret"], &[db]);
    let mut c = fresh_db(&mut admin, &cfg, db);
    c.execute("CREATE TABLE t (id integer PRIMARY KEY); INSERT INTO t VALUES (1)")
        .unwrap();

    // a session that holds a lock, one that waits for it, and one idle after a password change
    let mut holder = connect(&on(&cfg, db)).unwrap();
    holder.execute("BEGIN; UPDATE t SET id = 1").unwrap();
    let waiter_cfg = on(&cfg, db);
    let waiter = std::thread::spawn(move || {
        let mut w = connect(&waiter_cfg).unwrap();
        w.execute("UPDATE t SET id = 1")
    });
    let mut secret = connect(&on(&cfg, db)).unwrap();
    secret
        .execute("CREATE ROLE kubiq_live_secret PASSWORD 'hunter2'")
        .unwrap();
    let prepared = int(
        &mut c,
        "SELECT current_setting('max_prepared_transactions')::int",
    ) > 0;
    if prepared {
        let mut p = connect(&on(&cfg, db)).unwrap();
        p.execute("BEGIN; INSERT INTO t VALUES (2); PREPARE TRANSACTION 'kubiq_live_gid'")
            .unwrap();
    } else {
        eprintln!("max_prepared_transactions is 0: the prepared transaction is skipped");
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let act = loop {
        let act = c.activity(Some(db), None).unwrap().unwrap();
        if act.sessions.iter().any(|s| !s.blocked_by.is_empty())
            || std::time::Instant::now() > deadline
        {
            break act;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let own = act
        .sessions
        .iter()
        .find(|s| s.own)
        .expect("this session is listed");
    let blocked = act
        .sessions
        .iter()
        .find(|s| !s.blocked_by.is_empty())
        .expect("a session waits");
    assert_eq!(blocked.wait_event_type.as_deref(), Some("Lock"));
    let holder_row = act
        .sessions
        .iter()
        .find(|s| s.pid == blocked.blocked_by[0])
        .unwrap();
    assert!(holder_row.in_transaction && holder_row.idle_in_transaction());
    assert!(holder_row.xact_secs.is_some() && holder_row.backend_start.is_some());
    let redacted = act
        .sessions
        .iter()
        .find(|s| s.query.contains("kubiq_live_secret"))
        .unwrap();
    assert!(!redacted.query.contains("hunter2"), "{}", redacted.query);
    assert!(
        redacted.query.contains("PASSWORD 'xxxxxx'"),
        "{}",
        redacted.query
    );
    assert!(
        act.locks
            .iter()
            .any(|l| l.pid == holder_row.pid && l.granted && l.relation.as_deref() == Some("t"))
    );
    assert!(act.locks.iter().any(|l| l.pid == blocked.pid && !l.granted));
    assert_eq!(act.databases.iter().filter(|d| *d == db).count(), 1);
    assert!(act.stats.transactions > 0 && act.stats.sampled_at > 0.0);
    if prepared {
        assert!(
            act.prepared
                .iter()
                .any(|p| p.gid == "kubiq_live_gid" && p.database == db)
        );
        assert!(
            act.locks
                .iter()
                .any(|l| l.pid == 0 && l.prepared.as_deref() == Some("kubiq_live_gid"))
        );
    }
    let everything = c.activity(None, None).unwrap().unwrap();
    assert!(everything.sessions.len() >= act.sessions.len());

    // the guard: not this session, not a pid whose backend_start moved on
    let refused = c.signal_backend(own.pid, false, own.backend_start.as_deref(), None, None);
    assert!(
        matches!(&refused, Err(DbError::Query(m)) if m.contains("this session")),
        "{refused:?}"
    );
    // nor the reader, when the signal runs on another session
    let reader = c.signal_backend(blocked.pid, true, None, Some(blocked.pid), None);
    assert!(
        matches!(&reader, Err(DbError::Query(m)) if m.contains("this session")),
        "{reader:?}"
    );
    let moved = c.signal_backend(blocked.pid, true, Some("1.5"), None, None);
    assert!(
        matches!(&moved, Err(DbError::Query(m)) if m.contains("another session")),
        "{moved:?}"
    );
    // nor a session on another database than the caller named
    let elsewhere = c.signal_backend(blocked.pid, true, None, None, Some("kubiq_live_none"));
    assert!(
        matches!(&elsewhere, Err(DbError::Query(m)) if m.contains("another database")),
        "{elsewhere:?}"
    );
    assert_eq!(
        c.signal_backend(2_000_000_000, false, None, None, None)
            .unwrap(),
        Some(false)
    );
    // a cancel stops the waiter's statement, its session stays
    assert_eq!(
        c.signal_backend(
            blocked.pid,
            false,
            blocked.backend_start.as_deref(),
            None,
            None
        )
        .unwrap(),
        Some(true)
    );
    assert!(matches!(waiter.join().unwrap(), Err(DbError::Cancelled)));
    // a terminate ends the holder's session
    assert_eq!(
        c.signal_backend(
            holder_row.pid,
            true,
            holder_row.backend_start.as_deref(),
            None,
            holder_row.database.as_deref()
        )
        .unwrap(),
        Some(true)
    );
    assert!(holder.execute("SELECT 1").is_err());

    if prepared {
        c.execute("ROLLBACK PREPARED 'kubiq_live_gid'").unwrap();
    }
    drop(secret);
    drop(c);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
    admin.execute("DROP ROLE kubiq_live_secret").unwrap();
}

// ---- import and export over COPY ---------------------------------------------------------------

#[test]
fn copy_round_trips_and_a_failed_import_keeps_nothing() {
    use crate::pg::copy::{CopyDirection, CopyOptions, CopySource, CopySpec};
    use crate::pg::version::PgVersion;

    let Some(cfg) = server() else { return };
    let mut admin = connect(&cfg).unwrap();
    let db = "kubiq_live_copy";
    let mut c = fresh_db(&mut admin, &cfg, db);
    c.execute(
        "CREATE TABLE public.items (id int PRIMARY KEY, name text, price numeric(8,2), note text)",
    )
    .unwrap();
    c.execute(
        "INSERT INTO public.items SELECT n, 'item ' || n, n * 1.5, \
         CASE WHEN n % 3 = 0 THEN NULL ELSE 'a, \"quoted\"\nline' END \
         FROM generate_series(1, 2000) n",
    )
    .unwrap();
    let v = PgVersion(version(&mut c) as u32);
    let spec = |direction| CopySpec {
        direction,
        source: CopySource::Table {
            schema: "public".into(),
            name: "items".into(),
            columns: Vec::new(),
        },
        options: CopyOptions {
            header: true,
            ..CopyOptions::default()
        },
    };
    let digest = "SELECT md5(string_agg(i::text, '|' ORDER BY id)) FROM public.items i";
    let before = text(&mut c, digest);

    // Export.
    let mut file = Vec::new();
    let mut seen = 0;
    let out = c
        .copy_out(
            &spec(CopyDirection::Export).render(v).unwrap(),
            &mut file,
            &mut |n| {
                seen = n;
                true
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(out.bytes as usize, file.len());
    assert_eq!(seen as usize, file.len());
    assert!(file.starts_with(b"id,name,price,note\n"));

    // Truncate, then import.
    c.execute("TRUNCATE public.items").unwrap();
    let sql = spec(CopyDirection::Import).render(v).unwrap();
    let done = c
        .copy_in(&sql, &mut file.as_slice(), &mut |_| true, quiet())
        .unwrap()
        .unwrap();
    assert_eq!(done.rows, Some(2000));
    assert_eq!(done.bytes as usize, file.len());
    assert_eq!(text(&mut c, digest), before);

    // A bad row near the end: the statement fails, and no row of the file stays.
    c.execute("TRUNCATE public.items").unwrap();
    let mut bad = file.clone();
    bad.extend_from_slice(b"oops,x,1,y\n");
    let err = c
        .copy_in(&sql, &mut bad.as_slice(), &mut |_| true, quiet())
        .unwrap_err();
    assert!(err.to_string().contains("integer"), "{err}");
    assert_eq!(int(&mut c, "SELECT count(*) FROM public.items"), 0);

    // A stop part way through an import keeps nothing; the session still works.
    let stopped = c
        .copy_in(&sql, &mut file.as_slice(), &mut |_| false, quiet())
        .unwrap_err();
    assert!(matches!(stopped, DbError::Cancelled), "{stopped}");
    assert_eq!(int(&mut c, "SELECT count(*) FROM public.items"), 0);

    // A stop after the server rejected a row: the session is closed, and the next statement
    // runs on a new one and reads its own answer.
    let header = file.iter().position(|b| *b == b'\n').unwrap() + 1;
    let mut early = file[..header].to_vec();
    early.extend_from_slice(b"oops,x,1,y\n");
    early.extend_from_slice(&file[header..]);
    let lost = c
        .copy_in(&sql, &mut early.as_slice(), &mut |_| false, quiet())
        .unwrap_err();
    assert!(matches!(lost, DbError::Disconnected(_)), "{lost}");
    assert!(lost.to_string().contains("integer"), "{lost}");
    assert_eq!(int(&mut c, "SELECT 41 + 1"), 42);
    assert_eq!(int(&mut c, "SELECT count(*) FROM public.items"), 0);

    // A stop part way through an export cancels the server's statement.
    c.copy_in(&sql, &mut file.as_slice(), &mut |_| true, quiet())
        .unwrap();
    c.execute(
        "CREATE TABLE public.big AS SELECT n, repeat('x', 200) AS r FROM generate_series(1, 300000) n",
    )
    .unwrap();
    let mut sink = Vec::new();
    let big = CopySpec {
        source: CopySource::Table {
            schema: "public".into(),
            name: "big".into(),
            columns: Vec::new(),
        },
        ..spec(CopyDirection::Export)
    };
    let stopped = c
        .copy_out(&big.render(v).unwrap(), &mut sink, &mut |n| n < 100_000)
        .unwrap_err();
    assert!(matches!(stopped, DbError::Cancelled), "{stopped}");
    assert_eq!(int(&mut c, "SELECT count(*) FROM public.items"), 2000);

    // A view and a materialized view export through the generated SELECT.
    c.execute(
        "CREATE VIEW public.\"Cheap items\" AS SELECT id, name FROM public.items WHERE id <= 3",
    )
    .unwrap();
    c.execute("CREATE MATERIALIZED VIEW public.mv AS SELECT id FROM public.items WHERE id <= 2")
        .unwrap();
    for (name, columns, expect) in [
        (
            "Cheap items",
            vec!["name".to_string()],
            "name\nitem 1\nitem 2\nitem 3\n",
        ),
        ("mv", Vec::new(), "id\n1\n2\n"),
    ] {
        let view = CopySpec {
            source: CopySource::View {
                schema: "public".into(),
                name: name.into(),
                columns,
            },
            ..spec(CopyDirection::Export)
        };
        // the rows come in heap order, which is id order after the import above
        let sql = view.render(v).unwrap();
        let mut out = Vec::new();
        c.copy_out(&sql, &mut out, &mut |_| true).unwrap().unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), expect, "{sql}");
    }

    // An export runs in a read-only transaction: a view whose function writes fails, and the
    // write does not stay.
    c.execute(
        "CREATE TABLE public.side (n int);
         CREATE FUNCTION public.touch(n int) RETURNS int LANGUAGE sql VOLATILE \
           AS $$INSERT INTO public.side VALUES (n) RETURNING n$$;
         CREATE VIEW public.writes AS SELECT public.touch(id) AS id FROM public.items",
    )
    .unwrap();
    let writes = CopySpec {
        source: CopySource::View {
            schema: "public".into(),
            name: "writes".into(),
            columns: Vec::new(),
        },
        ..spec(CopyDirection::Export)
    };
    let refused = c
        .copy_out(&writes.render(v).unwrap(), &mut Vec::new(), &mut |_| true)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("read-only"), "{refused}");
    let rows = c
        .query("SELECT count(*)::text FROM public.side", None)
        .unwrap();
    assert_eq!(rows.rows[0][0], Value::Text("0".into()));

    // ON_ERROR ignore (17): the count of skipped rows arrives as a notice.
    if v.has(PgVersion::major(17)) {
        c.execute("TRUNCATE public.items").unwrap();
        let ignore = CopySpec {
            options: CopyOptions {
                header: true,
                on_error_ignore: true,
                ..CopyOptions::default()
            },
            ..spec(CopyDirection::Import)
        };
        let notices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = notices.clone();
        let done = c
            .copy_in(
                &ignore.render(v).unwrap(),
                &mut bad.as_slice(),
                &mut |_| true,
                std::sync::Arc::new(move |n| sink.lock().unwrap().push(n.message)),
            )
            .unwrap()
            .unwrap();
        assert_eq!(done.rows, Some(2000));
        let notices = notices.lock().unwrap();
        assert!(
            notices.iter().any(|m| m.contains("1 row was skipped")),
            "{notices:?}"
        );
    }

    drop(c);
    admin
        .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
        .unwrap();
}

// ---- object properties: databases, schemas, views, sequences, functions -------------------------

mod objects {
    use super::*;
    use crate::pg::objects::{
        CreateDatabaseOptions, DatabaseOptions, FunctionTarget, GrantTarget, OwnedBy, PgObject,
        PgObjectProps, PgObjectRef, SequenceOptions,
    };

    fn read(c: &mut Box<dyn Connection>, object: PgObjectRef) -> PgObjectProps {
        c.object_props(&object)
            .unwrap()
            .expect("PostgreSQL has object properties")
    }

    fn schema(db: &str, name: &str) -> PgObjectRef {
        PgObjectRef::Schema {
            database: Some(db.into()),
            name: name.into(),
        }
    }

    fn sequence(db: &str, name: &str) -> PgObjectRef {
        PgObjectRef::Sequence {
            database: Some(db.into()),
            schema: "app".into(),
            name: name.into(),
        }
    }

    fn function(db: &str, name: &str, args: Option<&str>) -> PgObjectRef {
        PgObjectRef::Function {
            database: Some(db.into()),
            schema: "app".into(),
            name: name.into(),
            args: args.map(String::from),
        }
    }

    fn view(db: &str, name: &str) -> PgObjectRef {
        PgObjectRef::View {
            database: Some(db.into()),
            schema: "app".into(),
            name: name.into(),
        }
    }

    const FIXTURE: &str = "CREATE SCHEMA app;
        COMMENT ON SCHEMA app IS 'the app';
        GRANT USAGE ON SCHEMA app TO kubiq_live_obj_reader;
        CREATE TABLE app.t (id integer PRIMARY KEY, name text);
        CREATE SEQUENCE app.s AS integer INCREMENT 5 START 10 MINVALUE 1 MAXVALUE 1000 CACHE 2 CYCLE;
        ALTER SEQUENCE app.s OWNED BY app.t.id;
        COMMENT ON SEQUENCE app.s IS 'ids';
        GRANT USAGE ON SEQUENCE app.s TO kubiq_live_obj_reader;
        CREATE FUNCTION app.add(a integer, b integer DEFAULT 1) RETURNS integer
          LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE COST 5
          SET search_path = app AS $$SELECT a + b$$;
        CREATE FUNCTION app.add(a text) RETURNS text LANGUAGE sql AS $$SELECT a || '!'$$;
        COMMENT ON FUNCTION app.add(integer, integer) IS 'adds';
        REVOKE EXECUTE ON FUNCTION app.add(integer, integer) FROM PUBLIC;
        GRANT EXECUTE ON FUNCTION app.add(integer, integer) TO kubiq_live_obj_reader;
        CREATE PROCEDURE app.touch(n integer) LANGUAGE plpgsql SECURITY DEFINER
          AS $$BEGIN PERFORM n; END$$;
        CREATE VIEW app.v WITH (security_barrier = true) AS SELECT id, name FROM app.t WHERE id > 0
          WITH LOCAL CHECK OPTION;
        CREATE MATERIALIZED VIEW app.mv AS SELECT id FROM app.t WITH NO DATA;
        CREATE INDEX mv_id ON app.mv (id);";

    #[test]
    fn object_props_read_and_the_ddl_runs_again() {
        let Some(cfg) = server() else { return };
        let mut admin = connect(&cfg).unwrap();
        let (db, scratch) = ("kubiq_live_objects", "kubiq_live_objects_scratch");
        let _ = admin.execute(&format!("DROP DATABASE IF EXISTS {scratch} WITH (FORCE)"));
        drop_roles(&mut admin, &cfg, &["kubiq_live_obj_reader"], &[db, scratch]);
        admin.execute("CREATE ROLE kubiq_live_obj_reader").unwrap();
        let mut c = fresh_db(&mut admin, &cfg, db);
        c.execute(FIXTURE).unwrap();
        c.execute("SELECT nextval('app.s')").unwrap();

        // the database
        admin
            .execute(&format!("COMMENT ON DATABASE {db} IS 'objects'"))
            .unwrap();
        let p = read(&mut c, PgObjectRef::Database { name: db.into() });
        assert!(p.roles.iter().any(|r| r == "kubiq_live_obj_reader"));
        let PgObject::Database(d) = &p.object else {
            panic!("a database")
        };
        assert_eq!(d.comment.as_deref(), Some("objects"));
        assert_eq!(d.encoding, "UTF8");
        assert!(d.allow_connections && !d.is_template && d.connection_limit == -1);
        assert!(d.size_bytes.is_some_and(|n| n > 0));
        assert!(d.privileges.iter().any(|g| g.grantee == "PUBLIC"));
        if version(&mut c) >= 150000 {
            assert!(d.locale_provider.is_some());
        }
        assert!(p.ddl.contains(&format!("CREATE DATABASE {db}")));

        // the schema
        let p = read(&mut c, schema(db, "app"));
        let PgObject::Schema(s) = &p.object else {
            panic!("a schema")
        };
        assert_eq!(s.comment.as_deref(), Some("the app"));
        let count = |label: &str| {
            s.counts
                .iter()
                .find(|r| r.label == label)
                .unwrap()
                .value
                .clone()
        };
        assert_eq!(count("Tables"), "1");
        assert_eq!(count("Sequences"), "1");
        assert_eq!(count("Functions"), "3");
        assert!(
            s.privileges
                .iter()
                .any(|g| g.grantee == "kubiq_live_obj_reader" && g.privileges == ["USAGE"])
        );

        // the sequence
        let p = read(&mut c, sequence(db, "s"));
        let PgObject::Sequence(q) = &p.object else {
            panic!("a sequence")
        };
        assert_eq!(
            (
                q.data_type.as_str(),
                q.start,
                q.increment,
                q.min,
                q.max,
                q.cache,
                q.cycle
            ),
            ("integer", 10, 5, 1, 1000, 2, true)
        );
        assert_eq!(
            q.owned_by,
            Some(OwnedBy {
                table: "t".into(),
                column: "id".into()
            })
        );
        // the value on disk runs ahead of `nextval` by the cache
        assert!(q.last_value.is_some_and(|n| n >= 10));

        // the functions: an overloaded name asks for its arguments
        let overloaded = c.object_props(&function(db, "add", None)).unwrap_err();
        assert!(
            overloaded.to_string().contains("overloaded"),
            "{overloaded}"
        );
        let p = read(&mut c, function(db, "add", Some("a integer, b integer")));
        let PgObject::Function(f) = &p.object else {
            panic!("a function")
        };
        assert_eq!(f.kind, 'f');
        assert_eq!(f.arguments, "a integer, b integer DEFAULT 1");
        assert_eq!(f.result.as_deref(), Some("integer"));
        assert_eq!(
            (f.language.as_str(), f.volatility, f.strict, f.parallel),
            ("sql", 'i', true, 's')
        );
        assert_eq!(f.cost, "5");
        assert_eq!(f.config, ["search_path=app"]);
        assert_eq!(f.body, "SELECT a + b");
        assert!(!f.privileges.iter().any(|g| g.grantee == "PUBLIC"));
        let p = read(&mut c, function(db, "touch", None));
        let PgObject::Function(t) = &p.object else {
            panic!("a procedure")
        };
        assert!(t.is_procedure() && t.security_definer && t.result.is_none());

        // the view and the materialized view
        let p = read(&mut c, view(db, "v"));
        let PgObject::View(v) = &p.object else {
            panic!("a view")
        };
        assert_eq!(v.general.relkind, 'v');
        assert!(v.general.options.iter().any(|o| o == "check_option=local"));
        assert!(
            v.general
                .options
                .iter()
                .any(|o| o == "security_barrier=true")
        );
        let p = read(&mut c, view(db, "mv"));
        let PgObject::View(mv) = &p.object else {
            panic!("a materialized view")
        };
        assert_eq!(mv.general.populated, Some(false));
        assert_eq!(mv.indexes.len(), 1);
        assert!(matches!(
            c.object_props(&view(db, "t")),
            Err(DbError::NotFound(_))
        ));

        // the DDL of the schema, the sequence and the functions, run in an empty database,
        // makes the same objects
        let objects = [
            schema(db, "app"),
            sequence(db, "s"),
            function(db, "add", Some("a integer, b integer")),
            function(db, "add", Some("a text")),
            function(db, "touch", None),
        ];
        let before: Vec<PgObjectProps> = objects.iter().map(|o| read(&mut c, o.clone())).collect();
        let mut s = fresh_db(&mut admin, &cfg, scratch);
        for p in &before {
            if let Err(e) = s.execute(&p.ddl) {
                panic!("the DDL does not run: {e}\n{}", p.ddl);
            }
            if matches!(p.object, PgObject::Schema(_)) {
                s.execute("CREATE TABLE app.t (id integer PRIMARY KEY, name text)")
                    .unwrap();
            }
        }
        let on_scratch = |o: &PgObjectRef| -> PgObjectRef {
            let mut o = o.clone();
            match &mut o {
                PgObjectRef::Schema { database, .. }
                | PgObjectRef::Sequence { database, .. }
                | PgObjectRef::Function { database, .. }
                | PgObjectRef::View { database, .. } => *database = Some(scratch.into()),
                PgObjectRef::Database { .. } => {}
            }
            o
        };
        for (o, was) in objects.iter().zip(&before) {
            let mut now = read(&mut s, on_scratch(o));
            if let (PgObject::Sequence(n), PgObject::Sequence(w)) = (&mut now.object, &was.object) {
                n.last_value = w.last_value;
            }
            if let (PgObject::Schema(n), PgObject::Schema(w)) = (&mut now.object, &was.object) {
                n.counts = w.counts.clone();
            }
            assert_eq!(now.object, was.object, "{o:?}");
            assert_eq!(now.ddl, was.ddl, "{o:?}");
        }

        // the database's DDL: its CREATE alone (it cannot run in a script), then the rest
        drop(s);
        admin
            .execute(&format!("DROP DATABASE {scratch} WITH (FORCE)"))
            .unwrap();
        let was = read(&mut admin, PgObjectRef::Database { name: db.into() });
        let ddl = was.ddl.replace(db, scratch);
        let from = ddl.find("CREATE DATABASE").unwrap();
        let (create, rest) = ddl[from..].split_once(";\n").unwrap();
        admin.execute(create).unwrap();
        admin.execute(rest).unwrap();
        let now = read(
            &mut admin,
            PgObjectRef::Database {
                name: scratch.into(),
            },
        );
        let (PgObject::Database(mut n), PgObject::Database(w)) = (now.object, was.object) else {
            panic!("two databases")
        };
        n.name = w.name.clone();
        n.size_bytes = w.size_bytes;
        assert_eq!(n, w);

        drop(c);
        for d in [scratch, db] {
            admin
                .execute(&format!("DROP DATABASE {d} WITH (FORCE)"))
                .unwrap();
        }
        admin.execute("DROP ROLE kubiq_live_obj_reader").unwrap();
    }

    #[test]
    fn every_object_change_applies() {
        let Some(cfg) = server() else { return };
        let mut admin = connect(&cfg).unwrap();
        let (db, made) = ("kubiq_live_objchange", "kubiq_live_objchange_made");
        for d in [made, "kubiq_live_objchange_renamed"] {
            let _ = admin.execute(&format!("DROP DATABASE IF EXISTS {d} WITH (FORCE)"));
        }
        drop_roles(&mut admin, &cfg, &["kubiq_live_obj_owner"], &[db]);
        admin.execute("CREATE ROLE kubiq_live_obj_owner").unwrap();
        let mut c = fresh_db(&mut admin, &cfg, db);
        c.execute(
            FIXTURE
                .replace("kubiq_live_obj_reader", "kubiq_live_obj_owner")
                .as_str(),
        )
        .unwrap();
        let v = version(&mut c);
        let owner = "kubiq_live_obj_owner".to_string();

        // database: create alone, then options, owner, comment, grants, rename, drop
        ok(
            &mut admin,
            &[PgChange::CreateDatabase {
                name: made.into(),
                options: CreateDatabaseOptions {
                    owner: Some(owner.clone()),
                    template: Some("template0".into()),
                    encoding: Some("UTF8".into()),
                    connection_limit: Some(3),
                    ..Default::default()
                },
            }],
        );
        ok(
            &mut admin,
            &[
                PgChange::SetDatabaseOptions {
                    name: made.into(),
                    options: DatabaseOptions {
                        connection_limit: Some(7),
                        is_template: Some(true),
                        allow_connections: Some(false),
                    },
                },
                PgChange::SetDatabaseComment {
                    name: made.into(),
                    comment: Some("made".into()),
                },
                PgChange::SetDatabaseOwner {
                    name: made.into(),
                    owner: "postgres".into(),
                },
                PgChange::RevokeOn {
                    object: GrantTarget::Database { name: made.into() },
                    grantee: Grantee::Public,
                    privileges: vec!["TEMPORARY".into()],
                },
                PgChange::GrantOn {
                    object: GrantTarget::Database { name: made.into() },
                    grantee: Grantee::Role(owner.clone()),
                    privileges: vec!["CREATE".into()],
                    with_grant: true,
                },
            ],
        );
        let p = read(&mut admin, PgObjectRef::Database { name: made.into() });
        let PgObject::Database(d) = &p.object else {
            panic!("a database")
        };
        assert_eq!(
            (
                d.connection_limit,
                d.is_template,
                d.allow_connections,
                d.owner.as_str()
            ),
            (7, true, false, "postgres")
        );
        assert_eq!(d.comment.as_deref(), Some("made"));
        let public = d.privileges.iter().find(|g| g.grantee == "PUBLIC").unwrap();
        assert_eq!(public.privileges, ["CONNECT"]);
        let granted = d.privileges.iter().find(|g| g.grantee == owner).unwrap();
        assert_eq!(granted.grantable, ["CREATE"]);
        ok(
            &mut admin,
            &[
                PgChange::SetDatabaseOptions {
                    name: made.into(),
                    options: DatabaseOptions {
                        is_template: Some(false),
                        allow_connections: Some(true),
                        ..Default::default()
                    },
                },
                PgChange::RenameDatabase {
                    from: made.into(),
                    to: "kubiq_live_objchange_renamed".into(),
                },
            ],
        );
        // a rename while a session is connected fails, and the hint names the Activity panel
        let mut busy = connect(&on(&cfg, "kubiq_live_objchange_renamed")).unwrap();
        busy.ping().unwrap();
        let rename = PgChange::RenameDatabase {
            from: "kubiq_live_objchange_renamed".into(),
            to: made.into(),
        };
        let e = apply(&mut admin, std::slice::from_ref(&rename)).unwrap_err();
        assert!(
            crate::pg::objects::failure_hint(&rename, &e).is_some_and(|h| h.contains("Activity")),
            "{e}"
        );
        drop(busy);
        ok(
            &mut admin,
            &[PgChange::DropDatabase {
                name: "kubiq_live_objchange_renamed".into(),
                force: v >= 130000,
            }],
        );

        // schema
        ok(
            &mut c,
            &[
                PgChange::CreateSchema {
                    name: "extra".into(),
                    owner: Some(owner.clone()),
                },
                PgChange::SetSchemaComment {
                    name: "extra".into(),
                    comment: Some("more".into()),
                },
                PgChange::GrantOn {
                    object: GrantTarget::Schema {
                        name: "extra".into(),
                    },
                    grantee: Grantee::Public,
                    privileges: vec!["USAGE".into()],
                    with_grant: false,
                },
                PgChange::RenameSchema {
                    from: "extra".into(),
                    to: "Extra".into(),
                },
                PgChange::SetSchemaOwner {
                    name: "Extra".into(),
                    owner: "postgres".into(),
                },
            ],
        );
        let p = read(&mut c, schema(db, "Extra"));
        let PgObject::Schema(s) = &p.object else {
            panic!("a schema")
        };
        assert_eq!(
            (s.owner.as_str(), s.comment.as_deref()),
            ("postgres", Some("more"))
        );
        assert!(s.privileges.iter().any(|g| g.grantee == "PUBLIC"));
        ok(
            &mut c,
            &[PgChange::DropSchema {
                name: "Extra".into(),
                cascade: false,
            }],
        );
        assert!(matches!(
            c.object_props(&schema(db, "Extra")),
            Err(DbError::NotFound(_))
        ));

        // view: replace with options, set an option, rename, owner, comment
        let vt = target("app", "v");
        ok(
            &mut c,
            &[
                PgChange::ReplaceView {
                    view: vt.clone(),
                    definition: "SELECT id, name, upper(name) AS shout FROM app.t;".into(),
                    options: vec!["check_option=cascaded".into()],
                },
                PgChange::SetViewOption {
                    view: vt.clone(),
                    name: "security_barrier".into(),
                    value: Some("true".into()),
                },
                PgChange::SetViewComment {
                    view: vt.clone(),
                    materialized: false,
                    comment: Some("shouting".into()),
                },
                PgChange::SetViewOwner {
                    view: vt.clone(),
                    materialized: false,
                    owner: owner.clone(),
                },
                PgChange::RenameView {
                    view: vt,
                    materialized: false,
                    to: "v2".into(),
                },
            ],
        );
        let p = read(&mut c, view(db, "v2"));
        let PgObject::View(vp) = &p.object else {
            panic!("a view")
        };
        assert_eq!(vp.columns.len(), 3);
        assert!(
            vp.general
                .options
                .iter()
                .any(|o| o == "check_option=cascaded")
        );
        assert!(
            vp.general
                .options
                .iter()
                .any(|o| o == "security_barrier=true")
        );
        assert_eq!(vp.general.comment.as_deref(), Some("shouting"));
        assert_eq!(vp.general.owner, owner);
        if v >= 150000 {
            ok(
                &mut c,
                &[PgChange::SetViewOption {
                    view: target("app", "v2"),
                    name: "security_invoker".into(),
                    value: Some("on".into()),
                }],
            );
        }

        // materialized view: refresh, then concurrently (it has a unique index)
        c.execute("CREATE UNIQUE INDEX mv_id_unique ON app.mv (id)")
            .unwrap();
        let mvt = target("app", "mv");
        ok(
            &mut c,
            &[PgChange::RefreshMaterializedView {
                view: mvt.clone(),
                concurrently: false,
                with_data: true,
            }],
        );
        ok(
            &mut c,
            &[
                PgChange::RefreshMaterializedView {
                    view: mvt.clone(),
                    concurrently: true,
                    with_data: true,
                },
                PgChange::SetViewComment {
                    view: mvt.clone(),
                    materialized: true,
                    comment: Some("fresh".into()),
                },
            ],
        );
        let p = read(&mut c, view(db, "mv"));
        let PgObject::View(mp) = &p.object else {
            panic!("a materialized view")
        };
        assert_eq!(mp.general.populated, Some(true));
        assert_eq!(mp.general.comment.as_deref(), Some("fresh"));

        // sequence: options, value, owner, comment, grants, rename
        let st = target("app", "s");
        ok(
            &mut c,
            &[
                PgChange::AlterSequence {
                    sequence: st.clone(),
                    options: SequenceOptions {
                        data_type: Some("bigint".into()),
                        increment: Some(2),
                        max: Some(None),
                        cache: Some(1),
                        cycle: Some(false),
                        owned_by: Some(None),
                        ..Default::default()
                    },
                },
                PgChange::SetSequenceValue {
                    sequence: st.clone(),
                    value: 41,
                    is_called: true,
                },
                PgChange::SetSequenceComment {
                    sequence: st.clone(),
                    comment: None,
                },
                PgChange::GrantOn {
                    object: GrantTarget::Sequence(st.clone()),
                    grantee: Grantee::Role(owner.clone()),
                    privileges: vec!["SELECT".into(), "UPDATE".into()],
                    with_grant: false,
                },
                PgChange::SetSequenceOwner {
                    sequence: st.clone(),
                    owner: owner.clone(),
                },
                PgChange::RenameSequence {
                    sequence: st,
                    to: "s2".into(),
                },
            ],
        );
        let p = read(&mut c, sequence(db, "s2"));
        let PgObject::Sequence(q) = &p.object else {
            panic!("a sequence")
        };
        assert_eq!(
            (q.data_type.as_str(), q.increment, q.max, q.cache, q.cycle),
            ("bigint", 2, i64::MAX, 1, false)
        );
        assert_eq!((q.owned_by.clone(), q.comment.clone()), (None, None));
        assert_eq!(q.last_value, Some(41));
        assert_eq!(q.owner, owner);
        assert_eq!(int(&mut c, "SELECT nextval('app.s2')"), 43);
        ok(
            &mut c,
            &[PgChange::AlterSequence {
                sequence: target("app", "s2"),
                options: SequenceOptions {
                    restart: Some(Some(100)),
                    ..Default::default()
                },
            }],
        );
        assert_eq!(int(&mut c, "SELECT nextval('app.s2')"), 100);

        // function: replace from its edited DDL, comment, owner, grants, rename; a procedure
        let p = read(&mut c, function(db, "add", Some("a text")));
        let PgObject::Function(f) = &p.object else {
            panic!("a function")
        };
        let edited = f.definition.replace("'!'", "'?'");
        let target_fn = f.target();
        ok(
            &mut c,
            &[
                PgChange::ReplaceFunction {
                    function: target_fn.clone(),
                    definition: edited,
                },
                PgChange::SetFunctionComment {
                    function: target_fn.clone(),
                    comment: Some("asks".into()),
                },
                PgChange::RevokeOn {
                    object: GrantTarget::Function(target_fn.clone()),
                    grantee: Grantee::Public,
                    privileges: vec!["EXECUTE".into()],
                },
                PgChange::SetFunctionOwner {
                    function: target_fn.clone(),
                    owner: owner.clone(),
                },
                PgChange::RenameFunction {
                    function: target_fn,
                    to: "ask".into(),
                },
            ],
        );
        assert_eq!(text(&mut c, "SELECT app.ask('x')").as_deref(), Some("x?"));
        let p = read(&mut c, function(db, "ask", None));
        let PgObject::Function(f) = &p.object else {
            panic!("a function")
        };
        assert_eq!(
            (f.owner.as_str(), f.comment.as_deref()),
            (owner.as_str(), Some("asks"))
        );
        assert!(!f.privileges.iter().any(|g| g.grantee == "PUBLIC"));
        let proc = FunctionTarget {
            schema: "app".into(),
            name: "touch".into(),
            args: "n integer".into(),
            procedure: true,
        };
        ok(
            &mut c,
            &[
                PgChange::SetFunctionComment {
                    function: proc.clone(),
                    comment: Some("touches".into()),
                },
                PgChange::RenameFunction {
                    function: proc,
                    to: "poke".into(),
                },
            ],
        );
        c.execute("CALL app.poke(1)").unwrap();

        drop(c);
        admin
            .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
            .unwrap();
        admin.execute("DROP ROLE kubiq_live_obj_owner").unwrap();
    }

    /// The connection's own pooled session on a database blocks its rename until
    /// `close_database` closes it.
    #[test]
    fn a_pooled_session_closes_before_its_database_is_renamed() {
        let Some(cfg) = server() else {
            return;
        };
        let mut admin = connect(&cfg).unwrap();
        let (db, to) = ("kubiq_live_pool", "kubiq_live_pool_renamed");
        admin
            .execute(&format!("DROP DATABASE IF EXISTS {to} WITH (FORCE)"))
            .unwrap();
        drop(fresh_db(&mut admin, &cfg, db));
        // the pool keeps a session on the database after the connection moves back home
        let home = admin.current_database().unwrap();
        admin.use_database(db).unwrap();
        admin.use_database(&home).unwrap();
        let rename = format!("ALTER DATABASE {db} RENAME TO {to}");
        let refused = admin.execute(&rename).unwrap_err().to_string();
        assert!(
            refused.contains("being accessed by other users"),
            "{refused}"
        );
        admin.close_database(db);
        admin.execute(&rename).unwrap();
        admin.execute(&format!("DROP DATABASE {to}")).unwrap();
    }

    /// A drop with FORCE ends the other sessions; a materialized view's query edit keeps its
    /// index, owner, comment and grants, and is refused while a view depends on it; a
    /// `BEGIN ATOMIC` function replaces; an aggregate's DDL runs again.
    #[test]
    fn force_drop_matview_rewrite_atomic_body_and_aggregate_ddl() {
        use crate::pg::objects::{KeptGrant, MatviewKeep};
        let Some(cfg) = server() else { return };
        let mut admin = connect(&cfg).unwrap();
        let (db, gone) = ("kubiq_live_objmore", "kubiq_live_objmore_gone");
        drop_roles(&mut admin, &cfg, &["kubiq_live_objmore_reader"], &[db]);
        admin
            .execute("CREATE ROLE kubiq_live_objmore_reader")
            .unwrap();
        let v = {
            let mut c = fresh_db(&mut admin, &cfg, db);
            version(&mut c)
        };

        // DROP DATABASE … WITH (FORCE) ends a session that holds the database
        if v >= 130000 {
            drop(fresh_db(&mut admin, &cfg, gone));
            let held = connect(&on(&cfg, gone)).unwrap();
            let plain = PgChange::DropDatabase {
                name: gone.into(),
                force: false,
            };
            assert!(
                apply(&mut admin, &[plain])
                    .unwrap_err()
                    .contains("other users")
            );
            ok(
                &mut admin,
                &[PgChange::DropDatabase {
                    name: gone.into(),
                    force: true,
                }],
            );
            drop(held);
            assert_eq!(
                int(
                    &mut admin,
                    &format!("SELECT count(*) FROM pg_database WHERE datname = '{gone}'")
                ),
                0
            );
        }

        let mut c = connect(&on(&cfg, db)).unwrap();
        c.execute(
            "CREATE SCHEMA app;
             CREATE TABLE app.t (id integer PRIMARY KEY, n integer);
             INSERT INTO app.t SELECT g, g * 10 FROM generate_series(1, 5) g;
             CREATE MATERIALIZED VIEW app.mv WITH (fillfactor = 70) AS SELECT id FROM app.t;
             CREATE UNIQUE INDEX mv_id ON app.mv (id);
             COMMENT ON MATERIALIZED VIEW app.mv IS 'ids';
             GRANT SELECT ON app.mv TO kubiq_live_objmore_reader WITH GRANT OPTION;",
        )
        .unwrap();
        let props = read(&mut c, view(db, "mv"));
        let PgObject::View(mv) = &props.object else {
            panic!("a view")
        };
        assert!(
            mv.general.rebuild_loses.is_empty(),
            "{:?}",
            mv.general.rebuild_loses
        );
        let keep = MatviewKeep {
            lost: mv.general.rebuild_loses.clone(),
            tablespace: mv.general.tablespace.clone(),
            options: mv.general.options.clone(),
            with_data: mv.general.populated.unwrap_or(true),
            indexes: mv.indexes.iter().map(|i| i.definition.clone()).collect(),
            owner: mv.general.owner.clone(),
            comment: mv.general.comment.clone(),
            grants: mv
                .privileges
                .iter()
                .map(|p| KeptGrant {
                    grantee: p.grantee.clone(),
                    privileges: p.privileges.clone(),
                    grantable: p.grantable.clone(),
                })
                .collect(),
            maintain: mv.general.maintain,
        };
        let rewrite = PgChange::ReplaceMaterializedView {
            view: target("app", "mv"),
            definition: "SELECT id, n FROM app.t WHERE id <= 3".into(),
            keep,
        };
        ok(&mut c, std::slice::from_ref(&rewrite));
        assert_eq!(int(&mut c, "SELECT count(*) FROM app.mv"), 3);
        let after = read(&mut c, view(db, "mv"));
        let PgObject::View(mv2) = &after.object else {
            panic!("a view")
        };
        assert_eq!(mv2.columns.len(), 2);
        assert_eq!(mv2.indexes.len(), 1);
        assert!(mv2.indexes[0].unique);
        assert_eq!(mv2.general.comment.as_deref(), Some("ids"));
        assert_eq!(mv2.general.options, ["fillfactor=70"]);
        let reader = mv2
            .privileges
            .iter()
            .find(|p| p.grantee == "kubiq_live_objmore_reader")
            .expect("the grant is kept");
        assert_eq!(reader.grantable, ["SELECT"]);
        // a view that depends on it: the drop is refused, and the transaction keeps it
        c.execute("CREATE VIEW app.on_mv AS SELECT id FROM app.mv")
            .unwrap();
        let refused = apply(&mut c, &[rewrite]).unwrap_err();
        assert!(refused.contains("depend on"), "{refused}");
        assert_eq!(int(&mut c, "SELECT count(*) FROM app.mv"), 3);
        // what a rebuild cannot keep is read, one kind after another
        c.execute(
            "COMMENT ON COLUMN app.mv.id IS 'key';
             GRANT SELECT (n) ON app.mv TO kubiq_live_objmore_reader;
             CREATE STATISTICS app.mv_st ON id, n FROM app.mv;
             ALTER MATERIALIZED VIEW app.mv ALTER COLUMN n SET STATISTICS 50;",
        )
        .unwrap();
        let PgObject::View(mv3) = &read(&mut c, view(db, "mv")).object else {
            panic!("a view")
        };
        assert_eq!(
            mv3.general.rebuild_loses,
            [
                "column privileges",
                "column comments",
                "extended statistics",
                "column statistics targets"
            ]
        );

        // a BEGIN ATOMIC body (14): pg_get_functiondef's text replaces the function
        if v >= 140000 {
            c.execute(
                "CREATE FUNCTION app.sign(a int) RETURNS int LANGUAGE sql \
                 BEGIN ATOMIC SELECT CASE WHEN a > 0 THEN 1 ELSE 0 END; END",
            )
            .unwrap();
            let props = read(&mut c, function(db, "sign", None));
            let PgObject::Function(f) = &props.object else {
                panic!("a function")
            };
            assert!(f.definition.contains("BEGIN ATOMIC"), "{}", f.definition);
            let edited = f.definition.replace("ELSE 0", "ELSE -1");
            ok(
                &mut c,
                &[PgChange::ReplaceFunction {
                    function: f.target(),
                    definition: edited.replace("(a integer)", "(a int)"),
                }],
            );
            assert_eq!(int(&mut c, "SELECT app.sign(-5)"), -1);

            // a `CASE` in the body and an `AS case` label, through the prepared statement
            ok(
                &mut c,
                &[PgChange::ReplaceFunction {
                    function: f.target(),
                    definition: "CREATE OR REPLACE FUNCTION app.sign(a int) RETURNS int \
                                 LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN a > 0 THEN a * 2 \
                                 ELSE 0 END AS case; END"
                        .into(),
                }],
            );
            assert_eq!(int(&mut c, "SELECT app.sign(4)"), 8);

            // a second statement after the body: the scan refuses it, and so does the server
            c.execute("CREATE TABLE app.zz (n int)").unwrap();
            let smuggled = "CREATE OR REPLACE FUNCTION app.sign(a int) RETURNS int LANGUAGE sql \
                            BEGIN ATOMIC SELECT 1 AS case; END; DROP TABLE app.zz; END";
            let refused = apply(
                &mut c,
                &[PgChange::ReplaceFunction {
                    function: f.target(),
                    definition: smuggled.into(),
                }],
            )
            .unwrap_err();
            assert!(refused.contains("nothing may follow"), "{refused}");
            let server = c
                .execute_one(
                    "CREATE OR REPLACE FUNCTION app.sign(a int) RETURNS int LANGUAGE sql \
                     BEGIN ATOMIC SELECT 1; END; DROP TABLE app.zz",
                    &crate::model::ExecOptions::default(),
                )
                .unwrap_err()
                .to_string();
            assert!(server.contains("multiple commands"), "{server}");
            assert_eq!(int(&mut c, "SELECT count(*) FROM app.zz"), 0);
        }

        // an aggregate's DDL runs again after a drop
        c.execute(
            "CREATE FUNCTION app.acc(s int, x int) RETURNS int LANGUAGE sql IMMUTABLE \
               AS $$SELECT s + x$$;
             CREATE AGGREGATE app.total(int) (SFUNC = app.acc, STYPE = int, INITCOND = '0', \
               COMBINEFUNC = app.acc, PARALLEL = SAFE);
             CREATE AGGREGATE app.top(int) (SFUNC = int4larger, STYPE = int, SORTOP = >);",
        )
        .unwrap();
        for name in ["total", "top"] {
            let props = read(&mut c, function(db, name, None));
            let PgObject::Function(f) = &props.object else {
                panic!("a function")
            };
            assert!(props.ddl.contains("CREATE AGGREGATE"), "{}", props.ddl);
            let create = props
                .ddl
                .split("\n\n")
                .find(|block| block.starts_with("CREATE AGGREGATE"))
                .expect("the CREATE block")
                .to_string();
            c.execute(&format!(
                "DROP AGGREGATE app.{name}({})",
                f.identity_arguments
            ))
            .unwrap();
            c.execute(&create).unwrap();
        }
        assert_eq!(int(&mut c, "SELECT app.total(n) FROM app.t"), 150);
        assert_eq!(int(&mut c, "SELECT app.top(n) FROM app.t"), 50);

        drop(c);
        admin
            .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
            .unwrap();
    }
}
