//! The advanced mode's edits: one structured change per user action, rendered to SQL by a pure
//! function.
//!
//! A change travels as a structure and never as rendered SQL (the database family's rule): the
//! interface renders it for the preview with [`render`], and the host renders it again to run it,
//! so the host stays authoritative. A batch is a `Vec<PgChange>` and runs as one unit
//! ([`batch_is_transactional`] says whether that unit can be a transaction).

use std::fmt;

use super::{qualified, quote_ident, quote_literal};

use serde::{Deserialize, Serialize};

/// The table a table-level change acts on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableTarget {
    pub schema: String,
    pub name: String,
}

/// A new column.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: String,
    /// The type as SQL text (`text`, `numeric(10,2)`, `timestamptz`).
    pub data_type: String,
    pub not_null: bool,
    /// The default as an SQL expression.
    pub default: Option<String>,
    pub comment: Option<String>,
}

/// A new index.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    /// `None` lets the server choose the name.
    pub name: Option<String>,
    pub unique: bool,
    /// The access method; `None` is `btree`.
    pub method: Option<String>,
    /// Column names, or expressions in parentheses, each with an optional `DESC`.
    pub columns: Vec<String>,
    /// A partial index's predicate.
    pub predicate: Option<String>,
    /// `CREATE INDEX CONCURRENTLY`. It cannot run inside a transaction.
    pub concurrently: bool,
}

/// A role's attributes. `None` in [`PgChange::AlterRole`] leaves the attribute as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleAttrs {
    pub login: Option<bool>,
    pub superuser: Option<bool>,
    pub createdb: Option<bool>,
    pub createrole: Option<bool>,
    pub inherit: Option<bool>,
    pub replication: Option<bool>,
    pub bypassrls: Option<bool>,
    /// `-1` is no limit.
    pub connection_limit: Option<i32>,
    /// `Some(None)` clears the expiry (`VALID UNTIL 'infinity'`).
    pub valid_until: Option<Option<String>>,
    pub password: Option<RolePassword>,
}

/// A role password. Its `Debug` and the preview never show it: [`render`] writes `'xxxxxx'` for
/// [`Render::Preview`], and its SCRAM-SHA-256 verifier ([`super::scram`]) for [`Render::Run`]. The
/// clear text never leaves the host.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePassword(pub String);

impl fmt::Debug for RolePassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RolePassword(..)")
    }
}

/// One edit. Table-level changes name their table; role changes name their role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PgChange {
    // ── Table ────────────────────────────────────────────────────────
    RenameTable { table: TableTarget, to: String },
    SetOwner { table: TableTarget, owner: String },
    /// `None` is `pg_default`.
    SetTablespace { table: TableTarget, tablespace: Option<String> },
    SetTableComment { table: TableTarget, comment: Option<String> },
    // ── Columns ──────────────────────────────────────────────────────
    AddColumn { table: TableTarget, column: ColumnDef },
    DropColumn { table: TableTarget, name: String, cascade: bool },
    RenameColumn { table: TableTarget, from: String, to: String },
    /// `using` is the `USING` expression of a conversion the server cannot do implicitly.
    SetColumnType { table: TableTarget, name: String, data_type: String, using: Option<String> },
    SetNotNull { table: TableTarget, name: String, not_null: bool },
    /// `None` drops the default.
    SetColumnDefault { table: TableTarget, name: String, default: Option<String> },
    SetColumnComment { table: TableTarget, name: String, comment: Option<String> },
    // ── Constraints and indexes ──────────────────────────────────────
    /// `definition` is the constraint body (`PRIMARY KEY (id)`, `CHECK (qty > 0)`,
    /// `FOREIGN KEY (c) REFERENCES t (id)`).
    AddConstraint { table: TableTarget, name: Option<String>, definition: String },
    DropConstraint { table: TableTarget, name: String, cascade: bool },
    CreateIndex { table: TableTarget, index: IndexDef },
    /// `schema` is the index's schema (the table's).
    DropIndex { schema: String, name: String, concurrently: bool },
    // ── Privileges ───────────────────────────────────────────────────
    /// `grantee` is a role name or `PUBLIC`; `privileges` are keywords from
    /// [`super::acl::TABLE_PRIVILEGES`].
    Grant { table: TableTarget, grantee: String, privileges: Vec<String>, with_grant: bool },
    Revoke { table: TableTarget, grantee: String, privileges: Vec<String> },
    // ── Roles ────────────────────────────────────────────────────────
    CreateRole { name: String, attrs: RoleAttrs },
    AlterRole { name: String, attrs: RoleAttrs },
    RenameRole { from: String, to: String },
    DropRole { name: String },
    SetRoleComment { name: String, comment: Option<String> },
    GrantMembership { role: String, member: String, admin: bool },
    RevokeMembership { role: String, member: String },
    /// `ALTER ROLE … SET name = value`; `None` resets it.
    SetRoleParameter { role: String, name: String, value: Option<String> },
}

/// What a rendering is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Render {
    /// The preview: secrets masked.
    Preview,
    /// The statement the host runs. A password renders as its verifier, which is still a secret:
    /// the host logs and reports the [`Render::Preview`] text of a change [`carries_secret`].
    Run,
}

/// Whether the change's [`Render::Run`] text carries a secret (a role password).
pub fn carries_secret(change: &PgChange) -> bool {
    matches!(
        change,
        PgChange::CreateRole { attrs: RoleAttrs { password: Some(_), .. }, .. }
            | PgChange::AlterRole { attrs: RoleAttrs { password: Some(_), .. }, .. }
    )
}

/// The statements one change renders to, each without its trailing `;`. An invalid change (an
/// empty name, a type with a `;`, no privileges) is an error that names the field.
pub fn render(change: &PgChange, mode: Render) -> Result<Vec<String>, String> {
    use PgChange::*;
    let one = |s: String| Ok(vec![s]);
    match change {
        RenameTable { table, to } => one(format!("ALTER TABLE {} RENAME TO {}", tbl(table)?, ident("new table name", to)?)),
        SetOwner { table, owner } => one(format!("ALTER TABLE {} OWNER TO {}", tbl(table)?, ident("owner", owner)?)),
        SetTablespace { table, tablespace } => {
            let ts = match tablespace {
                Some(t) => ident("tablespace", t)?,
                None => "pg_default".to_string(),
            };
            one(format!("ALTER TABLE {} SET TABLESPACE {ts}", tbl(table)?))
        }
        SetTableComment { table, comment } => {
            one(format!("COMMENT ON TABLE {} IS {}", tbl(table)?, comment_text(comment)))
        }
        AddColumn { table, column } => {
            let t = tbl(table)?;
            let name = ident("column name", &column.name)?;
            let mut sql = format!(
                "ALTER TABLE {t} ADD COLUMN {name} {}",
                fragment("data type", &column.data_type)?
            );
            if let Some(default) = &column.default {
                sql.push_str(&format!(" DEFAULT {}", fragment("default", default)?));
            }
            if column.not_null {
                sql.push_str(" NOT NULL");
            }
            let mut out = vec![sql];
            if let Some(comment) = &column.comment {
                out.push(format!("COMMENT ON COLUMN {t}.{name} IS {}", quote_literal(comment)));
            }
            Ok(out)
        }
        DropColumn { table, name, cascade } => one(format!(
            "ALTER TABLE {} DROP COLUMN {}{}",
            tbl(table)?,
            ident("column name", name)?,
            if *cascade { " CASCADE" } else { "" }
        )),
        RenameColumn { table, from, to } => one(format!(
            "ALTER TABLE {} RENAME COLUMN {} TO {}",
            tbl(table)?,
            ident("column name", from)?,
            ident("new column name", to)?
        )),
        SetColumnType { table, name, data_type, using } => {
            let mut sql = format!(
                "ALTER TABLE {} ALTER COLUMN {} TYPE {}",
                tbl(table)?,
                ident("column name", name)?,
                fragment("data type", data_type)?
            );
            if let Some(using) = using {
                sql.push_str(&format!(" USING {}", fragment("using", using)?));
            }
            one(sql)
        }
        SetNotNull { table, name, not_null } => one(format!(
            "ALTER TABLE {} ALTER COLUMN {} {} NOT NULL",
            tbl(table)?,
            ident("column name", name)?,
            if *not_null { "SET" } else { "DROP" }
        )),
        SetColumnDefault { table, name, default } => {
            let action = match default {
                Some(d) => format!("SET DEFAULT {}", fragment("default", d)?),
                None => "DROP DEFAULT".to_string(),
            };
            one(format!(
                "ALTER TABLE {} ALTER COLUMN {} {action}",
                tbl(table)?,
                ident("column name", name)?
            ))
        }
        SetColumnComment { table, name, comment } => one(format!(
            "COMMENT ON COLUMN {}.{} IS {}",
            tbl(table)?,
            ident("column name", name)?,
            comment_text(comment)
        )),
        AddConstraint { table, name, definition } => {
            let named = match name {
                Some(n) => format!("CONSTRAINT {} ", ident("constraint name", n)?),
                None => String::new(),
            };
            one(format!(
                "ALTER TABLE {} ADD {named}{}",
                tbl(table)?,
                fragment("definition", definition)?
            ))
        }
        DropConstraint { table, name, cascade } => one(format!(
            "ALTER TABLE {} DROP CONSTRAINT {}{}",
            tbl(table)?,
            ident("constraint name", name)?,
            if *cascade { " CASCADE" } else { "" }
        )),
        CreateIndex { table, index } => {
            let mut sql = String::from("CREATE ");
            if index.unique {
                sql.push_str("UNIQUE ");
            }
            sql.push_str("INDEX ");
            if index.concurrently {
                sql.push_str("CONCURRENTLY ");
            }
            if let Some(name) = &index.name {
                sql.push_str(&ident("index name", name)?);
                sql.push(' ');
            }
            sql.push_str(&format!("ON {}", tbl(table)?));
            if let Some(method) = &index.method {
                sql.push_str(&format!(" USING {}", ident("index method", method)?));
            }
            if index.columns.is_empty() {
                return Err("index columns: empty".into());
            }
            let columns = index.columns.iter().map(|c| index_column(c)).collect::<Result<Vec<_>, _>>()?;
            sql.push_str(&format!(" ({})", columns.join(", ")));
            if let Some(predicate) = &index.predicate {
                sql.push_str(&format!(" WHERE {}", fragment("predicate", predicate)?));
            }
            one(sql)
        }
        DropIndex { schema, name, concurrently } => one(format!(
            "DROP INDEX {}{}",
            if *concurrently { "CONCURRENTLY " } else { "" },
            qualified(&nonempty("schema", schema)?, &nonempty("index name", name)?)
        )),
        Grant { table, grantee, privileges, with_grant } => one(format!(
            "GRANT {} ON TABLE {} TO {}{}",
            privilege_list(privileges)?,
            tbl(table)?,
            grantee_name(grantee)?,
            if *with_grant { " WITH GRANT OPTION" } else { "" }
        )),
        Revoke { table, grantee, privileges } => one(format!(
            "REVOKE {} ON TABLE {} FROM {}",
            privilege_list(privileges)?,
            tbl(table)?,
            grantee_name(grantee)?
        )),
        CreateRole { name, attrs } => {
            let name = ident("role name", name)?;
            let attrs = role_attrs(attrs, mode)?;
            one(if attrs.is_empty() {
                format!("CREATE ROLE {name}")
            } else {
                format!("CREATE ROLE {name} WITH {attrs}")
            })
        }
        AlterRole { name, attrs } => {
            let name = ident("role name", name)?;
            let attrs = role_attrs(attrs, mode)?;
            if attrs.is_empty() {
                return Err("role attributes: nothing to change".into());
            }
            one(format!("ALTER ROLE {name} WITH {attrs}"))
        }
        RenameRole { from, to } => one(format!(
            "ALTER ROLE {} RENAME TO {}",
            ident("role name", from)?,
            ident("new role name", to)?
        )),
        DropRole { name } => one(format!("DROP ROLE {}", ident("role name", name)?)),
        SetRoleComment { name, comment } => one(format!(
            "COMMENT ON ROLE {} IS {}",
            ident("role name", name)?,
            comment_text(comment)
        )),
        GrantMembership { role, member, admin } => one(format!(
            "GRANT {} TO {}{}",
            ident("role name", role)?,
            ident("member name", member)?,
            if *admin { " WITH ADMIN OPTION" } else { "" }
        )),
        RevokeMembership { role, member } => one(format!(
            "REVOKE {} FROM {}",
            ident("role name", role)?,
            ident("member name", member)?
        )),
        SetRoleParameter { role, name, value } => {
            let role = ident("role name", role)?;
            let param = name.trim();
            if param.is_empty()
                || !param.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            {
                return Err("parameter name: not a plain name".into());
            }
            one(match value {
                Some(v) => format!("ALTER ROLE {role} SET {param} = {}", quote_literal(v)),
                None => format!("ALTER ROLE {role} RESET {param}"),
            })
        }
    }
}

fn nonempty(field: &str, text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        Err(format!("{field}: empty"))
    } else {
        Ok(text.to_string())
    }
}

/// A quoted name; an empty one is an error naming `field`.
fn ident(field: &str, name: &str) -> Result<String, String> {
    nonempty(field, name).map(|n| quote_ident(&n))
}

fn tbl(table: &TableTarget) -> Result<String, String> {
    Ok(qualified(&nonempty("schema", &table.schema)?, &nonempty("table name", &table.name)?))
}

fn comment_text(comment: &Option<String>) -> String {
    comment.as_deref().map_or_else(|| "NULL".to_string(), quote_literal)
}

fn grantee_name(grantee: &str) -> Result<String, String> {
    if grantee.trim().eq_ignore_ascii_case("public") {
        Ok("PUBLIC".into())
    } else {
        ident("grantee", grantee)
    }
}

fn privilege_list(privileges: &[String]) -> Result<String, String> {
    if privileges.is_empty() {
        return Err("privileges: empty".into());
    }
    let mut out = Vec::new();
    for p in privileges {
        let up = p.trim().to_ascii_uppercase();
        if up == "ALL" {
            if privileges.len() > 1 {
                return Err("privileges: ALL cannot be combined with others".into());
            }
            return Ok("ALL PRIVILEGES".into());
        }
        if !super::acl::TABLE_PRIVILEGES.contains(&up.as_str()) {
            return Err(format!("privileges: unknown privilege {p:?}"));
        }
        out.push(up);
    }
    Ok(out.join(", "))
}

/// An SQL fragment the caller wrote: non-empty, one statement, no comment marker outside quotes.
///
/// The scan knows only plain `'…'` literals and `"…"` identifiers, so it refuses every form whose
/// end it cannot find the way the server does: a `$` outside quotes (dollar quoting, a positional
/// parameter), an `E'…'` escape string, and a backslash inside a literal (its meaning depends on
/// `standard_conforming_strings`). The rendered SQL runs on the simple protocol, which runs every
/// statement it is given, so a scan that ends a literal early would let a second statement through.
fn fragment(field: &str, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(format!("{field}: empty"));
    }
    let ident_char = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '$');
    let mut quote: Option<char> = None;
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None; // a doubled quote reopens on the next character
                } else if q == '\'' && c == '\\' {
                    return Err(format!("{field}: a backslash inside a string literal is not allowed"));
                }
            }
            None => match c {
                '\'' => {
                    let prefix = i.checked_sub(1).and_then(|p| chars.get(p));
                    let before = i.checked_sub(2).and_then(|p| chars.get(p));
                    if prefix.is_some_and(|p| p.eq_ignore_ascii_case(&'e')) && !ident_char(before) {
                        return Err(format!("{field}: an E'…' escape string is not allowed"));
                    }
                    quote = Some(c);
                }
                '"' => quote = Some(c),
                '$' => {
                    return Err(format!(
                        "{field}: a `$` outside quotes is not allowed (dollar quoting, parameters). \
                         Quote an identifier that contains one"
                    ))
                }
                ';' => return Err(format!("{field}: a `;` outside quotes is not allowed")),
                '-' if chars.get(i + 1) == Some(&'-') => {
                    return Err(format!("{field}: a comment is not allowed"))
                }
                '/' if chars.get(i + 1) == Some(&'*') => {
                    return Err(format!("{field}: a comment is not allowed"))
                }
                _ => {}
            },
        }
    }
    if quote.is_some() {
        return Err(format!("{field}: unbalanced quote"));
    }
    Ok(text.to_string())
}

/// One index key: a plain column name is quoted, an expression passes as a checked fragment.
/// Anything after the first word (`DESC`, `NULLS LAST`) is kept.
fn index_column(text: &str) -> Result<String, String> {
    let text = fragment("index column", text)?;
    let (head, rest) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
    let plain = head
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !head.starts_with(|c: char| c.is_ascii_digit());
    if plain {
        let rest = rest.trim();
        Ok(if rest.is_empty() { quote_ident(head) } else { format!("{} {rest}", quote_ident(head)) })
    } else {
        Ok(text)
    }
}

/// The attribute list of `CREATE ROLE` / `ALTER ROLE`, in a fixed order.
fn role_attrs(attrs: &RoleAttrs, mode: Render) -> Result<String, String> {
    let mut parts: Vec<String> = Vec::new();
    let mut flag = |value: Option<bool>, word: &str| {
        if let Some(on) = value {
            parts.push(if on { word.to_string() } else { format!("NO{word}") });
        }
    };
    flag(attrs.login, "LOGIN");
    flag(attrs.superuser, "SUPERUSER");
    flag(attrs.createdb, "CREATEDB");
    flag(attrs.createrole, "CREATEROLE");
    flag(attrs.inherit, "INHERIT");
    flag(attrs.replication, "REPLICATION");
    flag(attrs.bypassrls, "BYPASSRLS");
    if let Some(limit) = attrs.connection_limit {
        if limit < -1 {
            return Err("connection limit: below -1".into());
        }
        parts.push(format!("CONNECTION LIMIT {limit}"));
    }
    if let Some(password) = &attrs.password {
        if password.0.is_empty() {
            return Err("password: empty".into());
        }
        parts.push(match mode {
            Render::Preview => "PASSWORD 'xxxxxx'".to_string(),
            Render::Run => format!("PASSWORD {}", quote_literal(&super::scram::verifier(&password.0))),
        });
    }
    match &attrs.valid_until {
        Some(Some(when)) => {
            if when.trim().is_empty() {
                return Err("valid until: empty".into());
            }
            parts.push(format!("VALID UNTIL {}", quote_literal(when)));
        }
        Some(None) => parts.push("VALID UNTIL 'infinity'".to_string()),
        None => {}
    }
    Ok(parts.join(" "))
}

/// Whether the change runs `CONCURRENTLY`, which no transaction can hold.
fn is_concurrent(change: &PgChange) -> bool {
    match change {
        PgChange::CreateIndex { index, .. } => index.concurrently,
        PgChange::DropIndex { concurrently, .. } => *concurrently,
        _ => false,
    }
}

/// Refuse a batch that mixes a `CONCURRENTLY` index change with any other change. Such a batch
/// cannot be one transaction, so a failure half-way would leave the earlier changes in place. The
/// error carries the index of the first concurrent change.
pub fn validate_batch(changes: &[PgChange]) -> Result<(), (usize, String)> {
    match changes.iter().position(is_concurrent) {
        Some(at) if changes.len() > 1 => Err((
            at,
            "a CONCURRENTLY index change cannot run in a batch with other changes. \
             Apply it on its own"
                .into(),
        )),
        _ => Ok(()),
    }
}

/// Every statement of a batch, in order. A batch [`validate_batch`] refuses is an error.
pub fn render_batch(changes: &[PgChange], mode: Render) -> Result<Vec<String>, String> {
    validate_batch(changes).map_err(|(_, e)| e)?;
    let mut out = Vec::new();
    for change in changes {
        out.extend(render(change, mode)?);
    }
    Ok(out)
}

/// Whether the batch can run inside one transaction. `CREATE INDEX CONCURRENTLY` and
/// `DROP INDEX CONCURRENTLY` cannot. [`validate_batch`] keeps such a change alone in its batch.
pub fn batch_is_transactional(changes: &[PgChange]) -> bool {
    !changes.iter().any(is_concurrent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use PgChange::*;

    fn t() -> TableTarget {
        TableTarget { schema: "public".into(), name: "orders".into() }
    }

    fn run(c: &PgChange) -> Vec<String> {
        render(c, Render::Run).unwrap()
    }

    fn sql(c: &PgChange) -> String {
        let out = run(c);
        assert_eq!(out.len(), 1);
        out.into_iter().next().unwrap()
    }

    fn err(c: &PgChange) -> String {
        render(c, Render::Run).unwrap_err()
    }

    #[test]
    fn table_changes() {
        assert_eq!(sql(&RenameTable { table: t(), to: "Sales".into() }), "ALTER TABLE public.orders RENAME TO \"Sales\"");
        assert_eq!(sql(&SetOwner { table: t(), owner: "app".into() }), "ALTER TABLE public.orders OWNER TO app");
        assert_eq!(sql(&SetTablespace { table: t(), tablespace: Some("fast".into()) }), "ALTER TABLE public.orders SET TABLESPACE fast");
        assert_eq!(sql(&SetTablespace { table: t(), tablespace: None }), "ALTER TABLE public.orders SET TABLESPACE pg_default");
        assert_eq!(sql(&SetTableComment { table: t(), comment: Some("it's".into()) }), "COMMENT ON TABLE public.orders IS 'it''s'");
        assert_eq!(sql(&SetTableComment { table: t(), comment: None }), "COMMENT ON TABLE public.orders IS NULL");
    }

    #[test]
    fn column_changes() {
        let col = ColumnDef {
            name: "qty".into(),
            data_type: "numeric(10,2)".into(),
            not_null: true,
            default: Some("0".into()),
            comment: Some("how many".into()),
        };
        assert_eq!(
            run(&AddColumn { table: t(), column: col.clone() }),
            vec![
                "ALTER TABLE public.orders ADD COLUMN qty numeric(10,2) DEFAULT 0 NOT NULL",
                "COMMENT ON COLUMN public.orders.qty IS 'how many'",
            ]
        );
        let plain = ColumnDef { name: "n".into(), data_type: "text".into(), ..Default::default() };
        assert_eq!(sql(&AddColumn { table: t(), column: plain }), "ALTER TABLE public.orders ADD COLUMN n text");
        assert_eq!(sql(&DropColumn { table: t(), name: "n".into(), cascade: true }), "ALTER TABLE public.orders DROP COLUMN n CASCADE");
        assert_eq!(sql(&DropColumn { table: t(), name: "n".into(), cascade: false }), "ALTER TABLE public.orders DROP COLUMN n");
        assert_eq!(sql(&RenameColumn { table: t(), from: "a".into(), to: "b".into() }), "ALTER TABLE public.orders RENAME COLUMN a TO b");
        assert_eq!(
            sql(&SetColumnType { table: t(), name: "a".into(), data_type: "int".into(), using: Some("a::int".into()) }),
            "ALTER TABLE public.orders ALTER COLUMN a TYPE int USING a::int"
        );
        assert_eq!(sql(&SetColumnType { table: t(), name: "a".into(), data_type: "int".into(), using: None }), "ALTER TABLE public.orders ALTER COLUMN a TYPE int");
        assert_eq!(sql(&SetNotNull { table: t(), name: "a".into(), not_null: true }), "ALTER TABLE public.orders ALTER COLUMN a SET NOT NULL");
        assert_eq!(sql(&SetNotNull { table: t(), name: "a".into(), not_null: false }), "ALTER TABLE public.orders ALTER COLUMN a DROP NOT NULL");
        assert_eq!(sql(&SetColumnDefault { table: t(), name: "a".into(), default: Some("now()".into()) }), "ALTER TABLE public.orders ALTER COLUMN a SET DEFAULT now()");
        assert_eq!(sql(&SetColumnDefault { table: t(), name: "a".into(), default: None }), "ALTER TABLE public.orders ALTER COLUMN a DROP DEFAULT");
        assert_eq!(sql(&SetColumnComment { table: t(), name: "a".into(), comment: None }), "COMMENT ON COLUMN public.orders.a IS NULL");
    }

    #[test]
    fn constraint_and_index_changes() {
        assert_eq!(
            sql(&AddConstraint { table: t(), name: Some("pk".into()), definition: "PRIMARY KEY (id)".into() }),
            "ALTER TABLE public.orders ADD CONSTRAINT pk PRIMARY KEY (id)"
        );
        assert_eq!(
            sql(&AddConstraint { table: t(), name: None, definition: "CHECK (note <> ';')".into() }),
            "ALTER TABLE public.orders ADD CHECK (note <> ';')"
        );
        assert_eq!(sql(&DropConstraint { table: t(), name: "pk".into(), cascade: true }), "ALTER TABLE public.orders DROP CONSTRAINT pk CASCADE");
        let index = IndexDef {
            name: Some("by_ts".into()),
            unique: true,
            method: Some("btree".into()),
            columns: vec!["ts DESC".into(), "Region".into(), "(lower(name))".into()],
            predicate: Some("qty > 0".into()),
            concurrently: true,
        };
        assert_eq!(
            sql(&CreateIndex { table: t(), index }),
            "CREATE UNIQUE INDEX CONCURRENTLY by_ts ON public.orders USING btree (ts DESC, \"Region\", (lower(name))) WHERE qty > 0"
        );
        let bare = IndexDef { columns: vec!["a".into()], ..Default::default() };
        assert_eq!(sql(&CreateIndex { table: t(), index: bare }), "CREATE INDEX ON public.orders (a)");
        assert_eq!(sql(&DropIndex { schema: "public".into(), name: "by_ts".into(), concurrently: true }), "DROP INDEX CONCURRENTLY public.by_ts");
        assert_eq!(sql(&DropIndex { schema: "public".into(), name: "by_ts".into(), concurrently: false }), "DROP INDEX public.by_ts");
    }

    #[test]
    fn privilege_changes() {
        assert_eq!(
            sql(&Grant { table: t(), grantee: "app".into(), privileges: vec!["select".into(), "UPDATE".into()], with_grant: true }),
            "GRANT SELECT, UPDATE ON TABLE public.orders TO app WITH GRANT OPTION"
        );
        assert_eq!(
            sql(&Grant { table: t(), grantee: "PUBLIC".into(), privileges: vec!["ALL".into()], with_grant: false }),
            "GRANT ALL PRIVILEGES ON TABLE public.orders TO PUBLIC"
        );
        assert_eq!(
            sql(&Revoke { table: t(), grantee: "Bob".into(), privileges: vec!["INSERT".into()] }),
            "REVOKE INSERT ON TABLE public.orders FROM \"Bob\""
        );
    }

    #[test]
    fn role_changes() {
        let attrs = RoleAttrs {
            login: Some(true),
            superuser: Some(false),
            createdb: Some(true),
            connection_limit: Some(5),
            password: Some(RolePassword("p'w".into())),
            valid_until: Some(Some("2030-01-01".into())),
            ..Default::default()
        };
        assert_eq!(
            render(&CreateRole { name: "app".into(), attrs: attrs.clone() }, Render::Preview).unwrap(),
            vec!["CREATE ROLE app WITH LOGIN NOSUPERUSER CREATEDB CONNECTION LIMIT 5 PASSWORD 'xxxxxx' VALID UNTIL '2030-01-01'"]
        );
        let created = sql(&CreateRole { name: "app".into(), attrs: attrs.clone() });
        assert!(created.starts_with("CREATE ROLE app WITH LOGIN NOSUPERUSER CREATEDB CONNECTION LIMIT 5 PASSWORD 'SCRAM-SHA-256$4096:"));
        assert!(created.ends_with("' VALID UNTIL '2030-01-01'"));
        assert_eq!(sql(&CreateRole { name: "bare".into(), attrs: RoleAttrs::default() }), "CREATE ROLE bare");
        let all = RoleAttrs {
            createrole: Some(true),
            inherit: Some(false),
            replication: Some(true),
            bypassrls: Some(false),
            valid_until: Some(None),
            ..Default::default()
        };
        assert_eq!(
            sql(&AlterRole { name: "app".into(), attrs: all }),
            "ALTER ROLE app WITH CREATEROLE NOINHERIT REPLICATION NOBYPASSRLS VALID UNTIL 'infinity'"
        );
        assert_eq!(sql(&RenameRole { from: "a".into(), to: "b".into() }), "ALTER ROLE a RENAME TO b");
        assert_eq!(sql(&DropRole { name: "a".into() }), "DROP ROLE a");
        assert_eq!(sql(&SetRoleComment { name: "a".into(), comment: Some("x".into()) }), "COMMENT ON ROLE a IS 'x'");
        assert_eq!(sql(&GrantMembership { role: "g".into(), member: "m".into(), admin: true }), "GRANT g TO m WITH ADMIN OPTION");
        assert_eq!(sql(&GrantMembership { role: "g".into(), member: "m".into(), admin: false }), "GRANT g TO m");
        assert_eq!(sql(&RevokeMembership { role: "g".into(), member: "m".into() }), "REVOKE g FROM m");
        assert_eq!(
            sql(&SetRoleParameter { role: "a".into(), name: "statement_timeout".into(), value: Some("5s".into()) }),
            "ALTER ROLE a SET statement_timeout = '5s'"
        );
        assert_eq!(sql(&SetRoleParameter { role: "a".into(), name: "statement_timeout".into(), value: None }), "ALTER ROLE a RESET statement_timeout");
    }

    #[test]
    fn the_password_is_masked_in_the_preview_only() {
        let change = CreateRole {
            name: "app".into(),
            attrs: RoleAttrs { password: Some(RolePassword("s3cret".into())), ..Default::default() },
        };
        let preview = render(&change, Render::Preview).unwrap().join(";");
        assert_eq!(preview, "CREATE ROLE app WITH PASSWORD 'xxxxxx'");
        assert!(!preview.contains("s3cret"));
        let ran = run(&change).join(";");
        assert!(ran.contains("PASSWORD 'SCRAM-SHA-256$4096:"));
        assert!(!ran.contains("s3cret"));
        assert!(!format!("{change:?}").contains("s3cret"));
        assert!(carries_secret(&change));
        assert!(!carries_secret(&DropRole { name: "app".into() }));
    }

    #[test]
    fn a_fragment_cannot_end_its_literal_early() {
        let def = |d: &str| SetColumnDefault { table: t(), name: "a".into(), default: Some(d.into()) };
        // the review's bypass: an escape string ends where the scan does not think it does
        assert!(err(&def("E'\\''; DROP TABLE x; SELECT $a$'$a$")).contains("default"));
        assert!(err(&def("E'x'")).contains("escape string"));
        assert!(err(&def("e'x'")).contains("escape string"));
        assert!(err(&def("1 + E'x'")).contains("escape string"));
        assert!(err(&def("'a\\'")).contains("backslash"));
        assert!(err(&def("$$x$$")).contains("`$`"));
        assert!(err(&def("$a$x$a$")).contains("`$`"));
        assert!(err(&def("$1")).contains("`$`"));
        assert!(err(&def("col$x")).contains("`$`"));
        assert!(err(&def("1; COMMIT")).contains("`;`"));
        assert!(err(&def("1 -- x")).contains("comment"));
        assert!(err(&def("1 /* x */")).contains("comment"));
        // what stays allowed: plain literals with `$` and `;`, an identifier ending in e, quoted `$`
        assert!(render(&def("'$5; ok'"), Render::Run).is_ok());
        assert!(render(&def("type'x'"), Render::Run).is_ok());
        assert!(render(&def("\"a$b\" || 'it''s'"), Render::Run).is_ok());
        assert!(render(&def("\"back\\slash\""), Render::Run).is_ok());
    }

    #[test]
    fn a_concurrent_index_change_runs_alone() {
        let plain = CreateIndex { table: t(), index: IndexDef { columns: vec!["a".into()], ..Default::default() } };
        let conc = CreateIndex { table: t(), index: IndexDef { columns: vec!["a".into()], concurrently: true, ..Default::default() } };
        assert!(validate_batch(std::slice::from_ref(&conc)).is_ok());
        assert!(validate_batch(&[plain.clone(), plain.clone()]).is_ok());
        let (at, error) = validate_batch(&[plain.clone(), conc.clone()]).unwrap_err();
        assert_eq!(at, 1);
        assert!(error.contains("on its own"));
        assert!(render_batch(&[conc, plain], Render::Run).is_err());
    }

    #[test]
    fn invalid_changes_name_the_field() {
        let rename = |to: &str| RenameTable { table: t(), to: to.into() };
        assert!(err(&rename("")).contains("new table name"));
        assert!(err(&rename("  ")).contains("empty"));
        assert!(err(&RenameTable { table: TableTarget::default(), to: "x".into() }).contains("schema"));
        let col = |ty: &str| AddColumn { table: t(), column: ColumnDef { name: "a".into(), data_type: ty.into(), ..Default::default() } };
        assert!(err(&col("")).contains("data type"));
        assert!(err(&col("int; DROP TABLE x")).contains("`;`"));
        assert!(err(&col("int -- x")).contains("comment"));
        assert!(err(&col("int /* x */")).contains("comment"));
        assert!(err(&col("text 'a")).contains("unbalanced"));
        assert!(render(&col("varchar(3) DEFAULT ';'"), Render::Run).is_ok());
        assert!(err(&SetColumnDefault { table: t(), name: "a".into(), default: Some("1; x".into()) }).contains("default"));
        assert!(err(&SetColumnType { table: t(), name: "a".into(), data_type: "int".into(), using: Some("".into()) }).contains("using"));
        assert!(err(&AddConstraint { table: t(), name: None, definition: "".into() }).contains("definition"));
        assert!(err(&CreateIndex { table: t(), index: IndexDef::default() }).contains("columns"));
        let idx = |p: &str| CreateIndex { table: t(), index: IndexDef { columns: vec!["a".into()], predicate: Some(p.into()), ..Default::default() } };
        assert!(err(&idx("a; b")).contains("predicate"));
        let grant = |p: &[&str]| Grant { table: t(), grantee: "x".into(), privileges: p.iter().map(|s| s.to_string()).collect(), with_grant: false };
        assert!(err(&grant(&[])).contains("privileges"));
        assert!(err(&grant(&["DROP"])).contains("unknown"));
        assert!(err(&grant(&["ALL", "SELECT"])).contains("ALL"));
        assert!(err(&Grant { table: t(), grantee: "".into(), privileges: vec!["SELECT".into()], with_grant: false }).contains("grantee"));
        assert!(err(&CreateRole { name: "".into(), attrs: RoleAttrs::default() }).contains("role name"));
        assert!(err(&AlterRole { name: "a".into(), attrs: RoleAttrs::default() }).contains("nothing"));
        let pw = |p: &str| AlterRole { name: "a".into(), attrs: RoleAttrs { password: Some(RolePassword(p.into())), ..Default::default() } };
        assert!(err(&pw("")).contains("password"));
        let limit = AlterRole { name: "a".into(), attrs: RoleAttrs { connection_limit: Some(-2), ..Default::default() } };
        assert!(err(&limit).contains("connection limit"));
        assert!(err(&SetRoleParameter { role: "a".into(), name: "x; y".into(), value: None }).contains("parameter"));
    }

    #[test]
    fn a_batch_renders_in_order_and_stops_at_the_first_error() {
        let ok = vec![
            DropRole { name: "a".into() },
            AddColumn { table: t(), column: ColumnDef { name: "c".into(), data_type: "int".into(), comment: Some("x".into()), ..Default::default() } },
        ];
        assert_eq!(render_batch(&ok, Render::Run).unwrap().len(), 3);
        let bad = vec![DropRole { name: "a".into() }, DropRole { name: "".into() }];
        assert!(render_batch(&bad, Render::Run).is_err());
    }

    #[test]
    fn concurrent_index_work_is_not_transactional() {
        let plain = CreateIndex { table: t(), index: IndexDef { columns: vec!["a".into()], ..Default::default() } };
        let conc = CreateIndex { table: t(), index: IndexDef { columns: vec!["a".into()], concurrently: true, ..Default::default() } };
        let drop = DropIndex { schema: "public".into(), name: "i".into(), concurrently: true };
        assert!(batch_is_transactional(&[plain.clone()]));
        assert!(!batch_is_transactional(&[plain.clone(), conc]));
        assert!(!batch_is_transactional(&[plain, drop]));
    }
}
