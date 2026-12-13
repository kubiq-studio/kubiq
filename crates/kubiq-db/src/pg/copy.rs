//! Import and export: one `COPY … FROM STDIN` or `COPY … TO STDOUT`, as an option structure and
//! one pure builder.
//!
//! The data never touches a server-side path. The host streams a local file through the
//! driver's COPY protocol (`Connection::copy_in`, `Connection::copy_out`), so a remote host and a
//! tunnel work the same way, and no external program is involved.
//!
//! The builder takes the server version. An option the server lacks is an error that names the
//! option and the first release that has it ([`version::too_old`]). An option that does not go
//! with the direction or the format is an error too, so the statement a dialog shows is one that
//! can run.

use serde::{Deserialize, Serialize};

use super::version::{self, PgVersion};
use super::{qualified, quote_ident, quote_literal};

/// Which way the data goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CopyDirection {
    /// A file into a table: `COPY … FROM STDIN`.
    Import,
    /// A table into a file: `COPY … TO STDOUT`.
    Export,
}

impl CopyDirection {
    pub fn verb(self) -> &'static str {
        match self {
            CopyDirection::Import => "Import",
            CopyDirection::Export => "Export",
        }
    }
}

/// What the data comes from or goes to.
///
/// There is no query source. `copy_in_raw` and `copy_out_raw` send the statement over the simple
/// protocol, so a query pasted into `COPY (…)` could carry more statements, also on a read-only
/// connection. A [`CopySource::View`] is safe: the builder writes its whole `SELECT` from quoted
/// names.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CopySource {
    /// A table. An empty `columns` is every column, in table order.
    Table {
        schema: String,
        name: String,
        #[serde(default)]
        columns: Vec<String>,
    },
    /// A relation that `COPY … TO` cannot read by name: a view, a materialized view or a foreign
    /// table. Export only, as `COPY (SELECT columns FROM schema.name) TO STDOUT`. An empty
    /// `columns` is `*`.
    View {
        schema: String,
        name: String,
        #[serde(default)]
        columns: Vec<String>,
    },
}

impl CopySource {
    /// The source as a dialog and a job name it, quoted as SQL: `public.orders`.
    pub fn label(&self) -> String {
        match self {
            CopySource::Table { schema, name, .. } | CopySource::View { schema, name, .. } => {
                qualified(schema, name)
            }
        }
    }
}

/// `LOG_VERBOSITY`: what an import with `ON_ERROR ignore` says about the rows it skips.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CopyLogVerbosity {
    /// One notice with the count of skipped rows.
    #[default]
    Default,
    /// One notice for each skipped row too.
    Verbose,
    /// No notice (PostgreSQL 18).
    Silent,
}

impl CopyLogVerbosity {
    pub const ALL: [CopyLogVerbosity; 3] = [
        CopyLogVerbosity::Default,
        CopyLogVerbosity::Verbose,
        CopyLogVerbosity::Silent,
    ];

    pub fn sql(self) -> &'static str {
        match self {
            CopyLogVerbosity::Default => "default",
            CopyLogVerbosity::Verbose => "verbose",
            CopyLogVerbosity::Silent => "silent",
        }
    }
}

/// `FORMAT`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CopyFormat {
    #[default]
    Csv,
    Text,
    Binary,
}

impl CopyFormat {
    pub const ALL: [CopyFormat; 3] = [CopyFormat::Csv, CopyFormat::Text, CopyFormat::Binary];

    pub fn sql(self) -> &'static str {
        match self {
            CopyFormat::Csv => "csv",
            CopyFormat::Text => "text",
            CopyFormat::Binary => "binary",
        }
    }
}

/// The columns of `FORCE_QUOTE`, `FORCE_NOT_NULL` or `FORCE_NULL`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForceColumns {
    #[default]
    None,
    /// `*`: every column.
    All,
    Columns(Vec<String>),
}

impl ForceColumns {
    fn is_set(&self) -> bool {
        !matches!(self, ForceColumns::None)
    }
}

/// `COPY`'s options. `None` leaves an option at the server's default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct CopyOptions {
    pub format: CopyFormat,
    /// The first line holds the column names: written on export, skipped on import.
    pub header: bool,
    /// One character. Not in binary format.
    pub delimiter: Option<String>,
    /// One character. CSV only.
    pub quote: Option<String>,
    /// One character. CSV only.
    pub escape: Option<String>,
    /// The text that stands for NULL. Not in binary format.
    pub null: Option<String>,
    /// The file's encoding, `UTF8`, `LATIN1`. `None` is the client encoding.
    pub encoding: Option<String>,
    /// Export, CSV only.
    pub force_quote: ForceColumns,
    /// Import, CSV only.
    pub force_not_null: ForceColumns,
    /// Import, CSV only.
    pub force_null: ForceColumns,
    /// The text that stands for the column's default. Import only, not in binary format.
    pub default: Option<String>,
    /// `ON_ERROR ignore`: skip a row whose value does not convert. Import only, not in binary
    /// format.
    pub on_error_ignore: bool,
    /// `REJECT_LIMIT n`: fail when more than `n` rows were skipped. Needs `on_error_ignore`.
    pub reject_limit: Option<u64>,
    /// `LOG_VERBOSITY` (PostgreSQL 17). Import only. `None` is the server's default.
    pub log_verbosity: Option<CopyLogVerbosity>,
}

/// One import or export, as the host runs it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CopySpec {
    pub direction: CopyDirection,
    pub source: CopySource,
    pub options: CopyOptions,
}

/// What one COPY moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyOutcome {
    /// The bytes read from the file, or written to it.
    pub bytes: u64,
    /// The rows the server counted. An export does not know it.
    pub rows: Option<u64>,
}

impl CopySpec {
    /// The job's title: `Import public.orders`.
    pub fn label(&self) -> String {
        format!("{} {}", self.direction.verb(), self.source.label())
    }

    /// The statement, on a server of `version`.
    pub fn render(&self, version: PgVersion) -> Result<String, String> {
        render_copy(self, version)
    }
}

fn gate(on: bool, option: &str, at: PgVersion, server: PgVersion) -> Result<(), String> {
    if on && !server.has(at) {
        return Err(version::too_old(option, at, server));
    }
    Ok(())
}

/// One character, for `DELIMITER`, `QUOTE` and `ESCAPE`.
fn one_char(option: &str, text: &str) -> Result<String, String> {
    if text.chars().count() != 1 {
        return Err(format!("{option} takes one character, not '{text}'"));
    }
    Ok(quote_literal(text))
}

fn column_list(option: &str, columns: &[String]) -> Result<String, String> {
    if columns.is_empty() || columns.iter().any(|c| c.trim().is_empty()) {
        return Err(format!(
            "{option} needs at least one column name, and no empty name"
        ));
    }
    Ok(format!(
        "({})",
        columns
            .iter()
            .map(|c| quote_ident(c.trim()))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

fn force(
    option: &str,
    columns: &ForceColumns,
    all_gate: Option<PgVersion>,
    v: PgVersion,
) -> Result<Option<String>, String> {
    match columns {
        ForceColumns::None => Ok(None),
        ForceColumns::All => {
            if let Some(at) = all_gate {
                gate(true, &format!("{option} *"), at, v)?;
            }
            Ok(Some(format!("{option} *")))
        }
        ForceColumns::Columns(list) => Ok(Some(format!("{option} {}", column_list(option, list)?))),
    }
}

/// `COPY table [(columns)] FROM STDIN …`, `COPY table [(columns)] TO STDOUT …`, or for a view
/// `COPY (SELECT columns FROM view) TO STDOUT …`.
pub fn render_copy(spec: &CopySpec, v: PgVersion) -> Result<String, String> {
    if !v.has(PgVersion::MIN) {
        return Err(version::too_old("COPY options", PgVersion::MIN, v));
    }
    let import = spec.direction == CopyDirection::Import;
    let o = &spec.options;
    let (csv, binary) = (o.format == CopyFormat::Csv, o.format == CopyFormat::Binary);

    let head = match &spec.source {
        CopySource::Table {
            schema,
            name,
            columns,
        } => {
            if name.trim().is_empty() {
                return Err("COPY needs a table name".into());
            }
            let mut head = format!("COPY {}", qualified(schema, name));
            if !columns.is_empty() {
                head.push(' ');
                head.push_str(&column_list("The column list", columns)?);
            }
            head
        }
        CopySource::View {
            schema,
            name,
            columns,
        } => {
            if import {
                return Err("A view takes no import: COPY writes only into a table".into());
            }
            if name.trim().is_empty() {
                return Err("COPY needs a view name".into());
            }
            let select = if columns.is_empty() {
                "*".to_string()
            } else {
                let list = column_list("The column list", columns)?;
                list[1..list.len() - 1].to_string()
            };
            format!("COPY (SELECT {select} FROM {})", qualified(schema, name))
        }
    };

    let only = |on: bool, option: &str, ok: bool, why: &str| -> Result<(), String> {
        if on && !ok {
            return Err(format!("{option} {why}"));
        }
        Ok(())
    };
    only(
        o.header,
        "HEADER",
        !binary,
        "is not available in binary format",
    )?;
    gate(
        o.header && !csv,
        "HEADER in text format",
        version::COPY_TEXT_HEADER,
        v,
    )?;
    only(
        o.delimiter.is_some(),
        "DELIMITER",
        !binary,
        "is not available in binary format",
    )?;
    only(
        o.null.is_some(),
        "NULL",
        !binary,
        "is not available in binary format",
    )?;
    only(
        o.quote.is_some(),
        "QUOTE",
        csv,
        "is available only in CSV format",
    )?;
    only(
        o.escape.is_some(),
        "ESCAPE",
        csv,
        "is available only in CSV format",
    )?;
    gate(o.encoding.is_some(), "ENCODING", version::COPY_ENCODING, v)?;
    only(
        o.force_quote.is_set(),
        "FORCE_QUOTE",
        !import,
        "is available only on export",
    )?;
    only(
        o.force_quote.is_set(),
        "FORCE_QUOTE",
        csv,
        "is available only in CSV format",
    )?;
    for (set, option) in [
        (o.force_not_null.is_set(), "FORCE_NOT_NULL"),
        (o.force_null.is_set(), "FORCE_NULL"),
    ] {
        only(set, option, import, "is available only on import")?;
        only(set, option, csv, "is available only in CSV format")?;
    }
    gate(
        o.force_null.is_set(),
        "FORCE_NULL",
        version::COPY_FORCE_NULL,
        v,
    )?;
    only(
        o.default.is_some(),
        "DEFAULT",
        import,
        "is available only on import",
    )?;
    only(
        o.default.is_some(),
        "DEFAULT",
        !binary,
        "is not available in binary format",
    )?;
    gate(o.default.is_some(), "DEFAULT", version::COPY_DEFAULT, v)?;
    only(
        o.on_error_ignore,
        "ON_ERROR",
        import,
        "is available only on import",
    )?;
    only(
        o.on_error_ignore,
        "ON_ERROR",
        !binary,
        "is not available in binary format",
    )?;
    gate(o.on_error_ignore, "ON_ERROR", version::COPY_ON_ERROR, v)?;
    gate(
        o.reject_limit.is_some(),
        "REJECT_LIMIT",
        version::COPY_REJECT_LIMIT,
        v,
    )?;
    only(
        o.reject_limit.is_some(),
        "REJECT_LIMIT",
        o.on_error_ignore,
        "needs ON_ERROR ignore",
    )?;
    if o.reject_limit == Some(0) {
        return Err("REJECT_LIMIT takes a number of rows above 0".into());
    }
    let verbosity = o.log_verbosity;
    only(
        verbosity.is_some(),
        "LOG_VERBOSITY",
        import,
        "is available only on import",
    )?;
    gate(
        verbosity.is_some(),
        "LOG_VERBOSITY",
        version::COPY_LOG_VERBOSITY,
        v,
    )?;
    gate(
        verbosity == Some(CopyLogVerbosity::Silent),
        "LOG_VERBOSITY silent",
        version::COPY_LOG_SILENT,
        v,
    )?;

    let mut opts = vec![format!("FORMAT {}", o.format.sql())];
    if o.header {
        opts.push("HEADER true".into());
    }
    if let Some(d) = &o.delimiter {
        opts.push(format!("DELIMITER {}", one_char("DELIMITER", d)?));
    }
    if let Some(n) = &o.null {
        opts.push(format!("NULL {}", quote_literal(n)));
    }
    if let Some(d) = &o.default {
        opts.push(format!("DEFAULT {}", quote_literal(d)));
    }
    if let Some(q) = &o.quote {
        opts.push(format!("QUOTE {}", one_char("QUOTE", q)?));
    }
    if let Some(e) = &o.escape {
        opts.push(format!("ESCAPE {}", one_char("ESCAPE", e)?));
    }
    opts.extend(force("FORCE_QUOTE", &o.force_quote, None, v)?);
    opts.extend(force(
        "FORCE_NOT_NULL",
        &o.force_not_null,
        Some(version::COPY_FORCE_ALL),
        v,
    )?);
    opts.extend(force(
        "FORCE_NULL",
        &o.force_null,
        Some(version::COPY_FORCE_ALL),
        v,
    )?);
    if let Some(enc) = o.encoding.as_deref().map(str::trim) {
        if enc.is_empty() {
            return Err("ENCODING needs an encoding name".into());
        }
        opts.push(format!("ENCODING {}", quote_literal(enc)));
    }
    if o.on_error_ignore {
        opts.push("ON_ERROR ignore".into());
    }
    if let Some(n) = o.reject_limit {
        opts.push(format!("REJECT_LIMIT {n}"));
    }
    if let Some(level) = verbosity {
        opts.push(format!("LOG_VERBOSITY {}", level.sql()));
    }
    let end = if import { "FROM STDIN" } else { "TO STDOUT" };
    Ok(format!("{head} {end} ({})", opts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(direction: CopyDirection, options: CopyOptions) -> CopySpec {
        CopySpec {
            direction,
            source: CopySource::Table {
                schema: "public".into(),
                name: "Orders".into(),
                columns: vec!["id".into(), "total".into()],
            },
            options,
        }
    }

    const V16: PgVersion = PgVersion(160002);

    #[test]
    fn an_export_and_an_import_render() {
        let csv = CopyOptions {
            header: true,
            delimiter: Some(";".into()),
            null: Some("".into()),
            force_quote: ForceColumns::All,
            ..CopyOptions::default()
        };
        assert_eq!(
            table(CopyDirection::Export, csv).render(V16).unwrap(),
            "COPY public.\"Orders\" (id, total) TO STDOUT \
             (FORMAT csv, HEADER true, DELIMITER ';', NULL '', FORCE_QUOTE *)"
        );
        let import = CopyOptions {
            quote: Some("'".into()),
            escape: Some("\\".into()),
            force_null: ForceColumns::Columns(vec!["total".into()]),
            encoding: Some("LATIN1".into()),
            default: Some("\\D".into()),
            ..CopyOptions::default()
        };
        assert_eq!(
            table(CopyDirection::Import, import).render(V16).unwrap(),
            "COPY public.\"Orders\" (id, total) FROM STDIN (FORMAT csv, DEFAULT E'\\\\D', \
             QUOTE '''', ESCAPE E'\\\\', FORCE_NULL (total), ENCODING 'LATIN1')"
        );
    }

    #[test]
    fn the_label_is_quoted() {
        let spec = table(CopyDirection::Export, CopyOptions::default());
        assert_eq!(spec.label(), "Export public.\"Orders\"");
    }

    #[test]
    fn options_follow_the_direction_and_the_format() {
        let err = |direction, options| table(direction, options).render(V16).unwrap_err();
        let binary = |o: CopyOptions| CopyOptions {
            format: CopyFormat::Binary,
            ..o
        };
        assert!(
            err(
                CopyDirection::Export,
                binary(CopyOptions {
                    header: true,
                    ..Default::default()
                })
            )
            .contains("binary")
        );
        let text = CopyOptions {
            format: CopyFormat::Text,
            quote: Some("\"".into()),
            ..Default::default()
        };
        assert!(err(CopyDirection::Export, text).contains("only in CSV"));
        let fq = CopyOptions {
            force_quote: ForceColumns::All,
            ..Default::default()
        };
        assert!(err(CopyDirection::Import, fq).contains("only on export"));
        let fnn = CopyOptions {
            force_not_null: ForceColumns::Columns(vec!["id".into()]),
            ..Default::default()
        };
        assert!(err(CopyDirection::Export, fnn).contains("only on import"));
        let wide = CopyOptions {
            delimiter: Some("ab".into()),
            ..Default::default()
        };
        assert!(err(CopyDirection::Export, wide).contains("one character"));
        let limit = CopyOptions {
            reject_limit: Some(5),
            ..Default::default()
        };
        assert!(
            table(CopyDirection::Import, limit)
                .render(PgVersion(180000))
                .unwrap_err()
                .contains("needs ON_ERROR")
        );
    }

    #[test]
    fn the_gates_follow_the_server() {
        let at = |o: CopyOptions, v: u32| table(CopyDirection::Import, o).render(PgVersion(v));
        let ignore = CopyOptions {
            on_error_ignore: true,
            ..Default::default()
        };
        assert_eq!(
            at(ignore.clone(), 160000).unwrap_err(),
            "ON_ERROR needs PostgreSQL 17 or later; the server is 16"
        );
        assert!(
            at(ignore.clone(), 170000)
                .unwrap()
                .ends_with("(FORMAT csv, ON_ERROR ignore)")
        );
        let limit = CopyOptions {
            reject_limit: Some(10),
            ..ignore
        };
        assert!(
            at(limit.clone(), 170000)
                .unwrap_err()
                .contains("REJECT_LIMIT needs PostgreSQL 18")
        );
        assert!(
            at(limit, 180000)
                .unwrap()
                .ends_with("ON_ERROR ignore, REJECT_LIMIT 10)")
        );
        let default = CopyOptions {
            default: Some("D".into()),
            ..Default::default()
        };
        assert!(
            at(default.clone(), 150000)
                .unwrap_err()
                .contains("DEFAULT needs PostgreSQL 16")
        );
        assert!(at(default, 160000).is_ok());
        let all = CopyOptions {
            force_not_null: ForceColumns::All,
            ..Default::default()
        };
        assert!(
            at(all.clone(), 160000)
                .unwrap_err()
                .contains("FORCE_NOT_NULL * needs PostgreSQL 17")
        );
        assert!(at(all, 170000).unwrap().contains("FORCE_NOT_NULL *"));
        let text_header = CopyOptions {
            format: CopyFormat::Text,
            header: true,
            ..Default::default()
        };
        assert!(at(text_header.clone(), 140000).unwrap_err().contains("15"));
        assert!(at(text_header, 150000).is_ok());
        let fnull = CopyOptions {
            force_null: ForceColumns::Columns(vec!["id".into()]),
            ..Default::default()
        };
        assert!(at(fnull, 90300).unwrap_err().contains("9.4"));
    }

    #[test]
    fn a_view_exports_through_a_generated_select() {
        let view = |direction, columns: Vec<String>| CopySpec {
            direction,
            source: CopySource::View {
                schema: "Sales".into(),
                name: "by month".into(),
                columns,
            },
            options: CopyOptions::default(),
        };
        assert_eq!(
            view(CopyDirection::Export, Vec::new()).render(V16).unwrap(),
            "COPY (SELECT * FROM \"Sales\".\"by month\") TO STDOUT (FORMAT csv)"
        );
        assert_eq!(
            view(CopyDirection::Export, vec!["id".into(), "Total".into()])
                .render(V16)
                .unwrap(),
            "COPY (SELECT id, \"Total\" FROM \"Sales\".\"by month\") TO STDOUT (FORMAT csv)"
        );
        assert!(
            view(CopyDirection::Import, Vec::new())
                .render(V16)
                .unwrap_err()
                .contains("no import")
        );
        assert_eq!(
            view(CopyDirection::Export, Vec::new()).label(),
            "Export \"Sales\".\"by month\""
        );
    }

    #[test]
    fn log_verbosity_follows_the_server_and_the_direction() {
        let o = |level| CopyOptions {
            on_error_ignore: true,
            log_verbosity: Some(level),
            ..Default::default()
        };
        let at = |o: CopyOptions, v: u32| table(CopyDirection::Import, o).render(PgVersion(v));
        assert!(
            at(o(CopyLogVerbosity::Verbose), 170000)
                .unwrap()
                .ends_with("ON_ERROR ignore, LOG_VERBOSITY verbose)")
        );
        let alone = CopyOptions {
            log_verbosity: Some(CopyLogVerbosity::Verbose),
            ..Default::default()
        };
        assert!(
            at(alone, 160000)
                .unwrap_err()
                .contains("LOG_VERBOSITY needs PostgreSQL 17")
        );
        assert!(
            at(o(CopyLogVerbosity::Silent), 170000)
                .unwrap_err()
                .contains("silent needs PostgreSQL 18")
        );
        assert!(at(o(CopyLogVerbosity::Silent), 180000).is_ok());
        let export = table(
            CopyDirection::Export,
            CopyOptions {
                log_verbosity: Some(CopyLogVerbosity::Default),
                ..Default::default()
            },
        );
        assert!(
            export
                .render(PgVersion(180000))
                .unwrap_err()
                .contains("only on import")
        );
    }
}
