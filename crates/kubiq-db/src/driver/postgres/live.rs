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
    ColumnDef, IndexDef, PgChange, Render, RoleAttrs, RolePassword, TableTarget,
    batch_is_transactional, render_batch,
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

/// Run a batch the way the host does: rendered for running, one transaction when it can be one,
/// else statement by statement.
fn apply(c: &mut Box<dyn Connection>, changes: &[PgChange]) -> Result<(), String> {
    let statements = render_batch(changes, Render::Run)?;
    let tx = batch_is_transactional(changes);
    if tx {
        c.execute("BEGIN").map_err(|e| e.to_string())?;
    }
    for s in &statements {
        if let Err(e) = c.execute(s) {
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
        CREATE UNLOGGED TABLE app.scratch (k integer) WITH (fillfactor = 70);";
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
                grantee: "kubiq_live_grantee".into(),
                privileges: vec!["SELECT".into(), "UPDATE".into()],
                with_grant: true,
            },
            PgChange::Grant {
                table: t.clone(),
                grantee: "public".into(),
                privileges: vec!["ALL".into()],
                with_grant: false,
            },
            PgChange::Revoke {
                table: t.clone(),
                grantee: "PUBLIC".into(),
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
        assert_eq!(m.admin_grantors, [me.clone()]);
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
        let act = c.activity(Some(db)).unwrap().unwrap();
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
    let everything = c.activity(None).unwrap().unwrap();
    assert!(everything.sessions.len() >= act.sessions.len());

    // the guard: not this session, not a pid whose backend_start moved on
    let refused = c.signal_backend(own.pid, false, own.backend_start.as_deref());
    assert!(
        matches!(&refused, Err(DbError::Query(m)) if m.contains("this session")),
        "{refused:?}"
    );
    let moved = c.signal_backend(blocked.pid, true, Some("1.5"));
    assert!(
        matches!(&moved, Err(DbError::Query(m)) if m.contains("another session")),
        "{moved:?}"
    );
    assert_eq!(
        c.signal_backend(2_000_000_000, false, None).unwrap(),
        Some(false)
    );
    // a cancel stops the waiter's statement, its session stays
    assert_eq!(
        c.signal_backend(blocked.pid, false, blocked.backend_start.as_deref())
            .unwrap(),
        Some(true)
    );
    assert!(matches!(waiter.join().unwrap(), Err(DbError::Cancelled)));
    // a terminate ends the holder's session
    assert_eq!(
        c.signal_backend(holder_row.pid, true, holder_row.backend_start.as_deref())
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
