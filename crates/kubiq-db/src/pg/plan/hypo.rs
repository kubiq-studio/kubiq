//! What-if indexes with HypoPG (`inbox-postgres-advanced.md` §11.4, §12.3): the plan of a
//! statement as if an index existed, without building it.
//!
//! The driver runs it on one session (`Connection::explain_hypothetical`):
//!
//! 1. [`SCHEMA`] finds the extension. None: [`NOT_INSTALLED`].
//! 2. `BEGIN READ ONLY`.
//! 3. [`create`]: `hypopg_create_index('<CREATE INDEX …>')`. HypoPG keeps the index in the
//!    backend's memory only, so a read-only transaction allows it.
//! 4. A plain `EXPLAIN`. A hypothetical index changes only the planner's choice: `ANALYZE` would
//!    run the statement without it.
//! 5. The cancel is disarmed, then `ROLLBACK`, then [`drop_index`] on the `indexrelid` step 3
//!    returned, whatever happened. A rollback does not drop a hypothetical index, so the drop is
//!    what keeps the session clean for the next plan. It drops only the Try's own index: the
//!    user's own hypothetical indexes stay. [`reset`] is the fallback when the drop fails. When
//!    both fail, the plan is an error that says the session can still hold the index.
//!
//! The index statement is checked first ([`check_index`]): exactly one `CREATE INDEX`, which goes
//! to HypoPG as one quoted literal. HypoPG itself refuses any statement that is not a
//! `CREATE INDEX`, so this is a second wall, not the only one.

use super::Suggestion;
use crate::pg::{quote_ident, quote_literal};
use crate::sql::{self, Dialect};

/// The schema HypoPG is installed in, one row when it is installed in the session's database.
pub const SCHEMA: &str = "SELECT n.nspname FROM pg_extension e \
    JOIN pg_namespace n ON n.oid = e.extnamespace WHERE e.extname = 'hypopg'";

/// The probe a plan tab runs to decide whether it offers **Try**: one row when HypoPG is there.
pub const PROBE: &str = "SELECT 1 FROM pg_extension WHERE extname = 'hypopg'";

/// Why a what-if did not run on a database without the extension.
pub const NOT_INSTALLED: &str = "HypoPG is not installed in this database. Run CREATE EXTENSION \
    hypopg (the server needs the hypopg package) to try an index without building it";

/// Check one index statement for HypoPG: exactly one `CREATE INDEX`, any `;` at its end
/// removed. The statement as HypoPG gets it.
pub fn check_index(sql: &str) -> Result<String, String> {
    let body = sql
        .trim()
        .trim_end_matches(|c: char| c.is_whitespace() || c == ';');
    if body.is_empty() {
        return Err("the index statement is empty".into());
    }
    let analysis = sql::analyze(body, Dialect::Postgres);
    if let Some(e) = analysis.error {
        return Err(format!("the index statement does not parse: {}", e.message));
    }
    match analysis.statements.as_slice() {
        [one] if one.kind == "CREATE INDEX" => Ok(body.to_string()),
        [one] => Err(format!(
            "a hypothetical index takes one CREATE INDEX statement, not {}",
            one.kind
        )),
        _ => Err("a hypothetical index takes exactly one CREATE INDEX statement".into()),
    }
}

/// `SELECT indexrelid FROM <schema>.hypopg_create_index('<index>')`. `index` is checked
/// ([`check_index`]) and quoted as one literal.
pub fn create(schema: &str, index: &str) -> String {
    format!(
        "SELECT indexrelid FROM {}.hypopg_create_index({})",
        quote_ident(schema),
        quote_literal(index)
    )
}

/// Drop the one hypothetical index `oid`, the `indexrelid` [`create`] returned. Other
/// hypothetical indexes of the session stay.
pub fn drop_index(schema: &str, oid: u32) -> String {
    format!("SELECT {}.hypopg_drop_index({oid})", quote_ident(schema))
}

/// Drop every hypothetical index of the session. The fallback when [`drop_index`] fails.
pub fn reset(schema: &str) -> String {
    format!("SELECT {}.hypopg_reset()", quote_ident(schema))
}

/// The index statement a suggestion or a proposal can try: a `CreateIndex` suggestion's.
pub fn of_suggestion(s: &Suggestion) -> Option<&str> {
    match s {
        Suggestion::CreateIndex(sql) => Some(sql),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_create_index_is_tried() {
        assert_eq!(
            check_index("  CREATE INDEX ON \"public\".\"t\" (\"v\");  ").unwrap(),
            "CREATE INDEX ON \"public\".\"t\" (\"v\")"
        );
        assert!(check_index("CREATE UNIQUE INDEX i ON t (a, b)").is_ok());
        for bad in [
            "",
            ";",
            "DROP TABLE t",
            "CREATE INDEX ON t (v); DROP TABLE t",
            "SELECT 1",
            "CREATE INDEX ON t (",
        ] {
            assert!(check_index(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_statement_goes_quoted_to_the_extension_schema() {
        assert_eq!(
            create("public", "CREATE INDEX ON t ((v || 'x'))"),
            "SELECT indexrelid FROM public.hypopg_create_index('CREATE INDEX ON t ((v || ''x''))')"
        );
        assert_eq!(
            create("My S", "x"),
            "SELECT indexrelid FROM \"My S\".hypopg_create_index('x')"
        );
        assert_eq!(reset("public"), "SELECT public.hypopg_reset()");
        assert_eq!(
            drop_index("public", 13_543),
            "SELECT public.hypopg_drop_index(13543)"
        );
        assert_eq!(
            of_suggestion(&Suggestion::CreateIndex("CREATE INDEX ON t (v);".into())),
            Some("CREATE INDEX ON t (v);")
        );
        assert_eq!(of_suggestion(&Suggestion::Analyze("t".into())), None);
    }
}
