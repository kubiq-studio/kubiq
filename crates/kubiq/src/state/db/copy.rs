//! The Import / Export dialog of an advanced PostgreSQL connection: a file into a table, or a
//! table into a file, over `COPY`. State only; `ui/db/copy.rs` draws it.
//!
//! The options are `kubiq_db::pg::copy`'s own structure, so the footer shows exactly the
//! statement the host renders. An option the server version lacks is never shown: the dialog
//! asks the version gate. The file is a path on the host's machine, typed as text: the window
//! never opens it. A relative path is resolved by the host against the project's folder.

use gpui::Entity;
use gpui_component::input::InputState;

use kubiq_db::pg::copy::{
    CopyDirection, CopyFormat, CopyOptions, CopySource, CopySpec, ForceColumns,
};

use kubiq_db::pg::version::{COPY_TEXT_HEADER, PgVersion};
use kubiq_proto::ids::DbConnId;

/// The dialog's text fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CopyField {
    /// The file on the host.
    Path,
    /// Column names, separated by commas. Empty is every column.
    Columns,
    /// The text that stands for NULL. Empty is the format's default.
    Null,
    /// The file's encoding. Empty is the client encoding.
    Encoding,
    /// The text that stands for the column default (import, 16+).
    Default,
    /// `REJECT_LIMIT` (import, 18+).
    RejectLimit,
    /// `QUOTE`: one character (CSV).
    Quote,
    /// `ESCAPE`: one character (CSV).
    Escape,
    /// `FORCE_NOT_NULL` columns (import, CSV). `*` is every column.
    ForceNotNull,
    /// `FORCE_NULL` columns (import, CSV). `*` is every column.
    ForceNull,
}

impl CopyField {
    pub const ALL: [CopyField; 10] = [
        CopyField::Path,
        CopyField::Columns,
        CopyField::Null,
        CopyField::Encoding,
        CopyField::Default,
        CopyField::RejectLimit,
        CopyField::Quote,
        CopyField::Escape,
        CopyField::ForceNotNull,
        CopyField::ForceNull,
    ];

    pub fn placeholder(self) -> &'static str {
        match self {
            CopyField::Path => "data/orders.csv",
            CopyField::Columns => "Every column",
            CopyField::Null => "The format's default",
            CopyField::Encoding => "The client encoding",
            CopyField::Default => "None",
            CopyField::RejectLimit => "No limit",
            CopyField::Quote | CopyField::Escape => "\"",
            CopyField::ForceNotNull | CopyField::ForceNull => "No column",
        }
    }
}

/// The `DELIMITER` choices the dialog offers. `None` is the format's default.
pub const DELIMITERS: [(&str, Option<&str>); 5] = [
    ("Default", None),
    (",", Some(",")),
    (";", Some(";")),
    ("|", Some("|")),
    ("Tab", Some("\t")),
];

/// The dialog, while it is up.
pub struct CopyDialog {
    pub conn: DbConnId,
    /// The database the job runs in.
    pub database: Option<String>,
    pub direction: CopyDirection,
    pub schema: String,
    pub table: String,
    /// The source is a view, a materialized view or a foreign table: an export only, through
    /// `COPY (SELECT …) TO`.
    pub view: bool,
    pub options: CopyOptions,
    /// The server's version, read from the connection state; [`PgVersion::MIN`] when unknown.
    pub version: PgVersion,
    /// The text fields. Made in `build_db_widgets`, where there is a `Window`.
    pub fields: Vec<(CopyField, Entity<InputState>)>,
    /// What redraws the footer as a field changes. Goes with the dialog.
    pub watch: Vec<gpui::Subscription>,
}

impl CopyDialog {
    pub fn new(
        conn: DbConnId,
        database: Option<String>,
        direction: CopyDirection,
        schema: String,
        table: String,
        version: Option<PgVersion>,
    ) -> Self {
        Self {
            conn,
            database,
            direction,
            schema,
            table,
            view: false,
            options: CopyOptions {
                header: true,
                ..CopyOptions::default()
            },
            version: version.unwrap_or(PgVersion::MIN),
            fields: Vec::new(),
            watch: Vec::new(),
        }
    }

    pub fn import(&self) -> bool {
        self.direction == CopyDirection::Import
    }

    /// Whether the server has what `gate` introduced: the dialog shows only what it has.
    pub fn has(&self, gate: PgVersion) -> bool {
        self.version.has(gate)
    }

    /// The file the path field starts with: `<table>.csv`, in the project's folder. A path
    /// separator in the table's name becomes `_`, so the file never lands in another folder.
    pub fn default_path(&self) -> String {
        let ext = match self.options.format {
            CopyFormat::Csv => "csv",
            CopyFormat::Text => "txt",
            CopyFormat::Binary => "bin",
        };
        let stem: String = self
            .table
            .chars()
            .map(|c| if matches!(c, '/' | '\\') { '_' } else { c })
            .collect();
        format!("{stem}.{ext}")
    }

    /// A new format keeps only the options that go with it and the server has: before
    /// PostgreSQL 15, the text format has no header line.
    pub fn set_format(&mut self, format: CopyFormat) {
        let text_header = self.has(COPY_TEXT_HEADER);
        let o = &mut self.options;
        o.format = format;
        if format == CopyFormat::Text && !text_header {
            o.header = false;
        }
        if format != CopyFormat::Csv {
            o.quote = None;
            o.escape = None;
            o.force_quote = ForceColumns::None;
        }
        if format == CopyFormat::Binary {
            o.header = false;
            o.delimiter = None;
            o.on_error_ignore = false;
        }
        if !o.on_error_ignore {
            o.log_verbosity = None;
        }
    }

    /// The import or export as chosen. `text` reads a field.
    pub fn spec(&self, text: impl Fn(CopyField) -> String) -> CopySpec {
        let value = |f: CopyField| Some(text(f)).filter(|t| !t.is_empty());
        let mut options = self.options.clone();
        let binary = options.format == CopyFormat::Binary;
        if !binary {
            options.null = value(CopyField::Null);
        }
        options.encoding = value(CopyField::Encoding).map(|t| t.trim().to_string());
        if self.import() && !binary {
            options.default = value(CopyField::Default);
        }
        if options.on_error_ignore {
            // A text that is not a number reaches the builder as 0, which it refuses.
            options.reject_limit = value(CopyField::RejectLimit)
                .map(|t| t.trim().parse::<u64>().unwrap_or(0));
        }
        if !options.on_error_ignore || binary {
            options.log_verbosity = None;
        }
        if options.format == CopyFormat::Csv {
            // A value that is not one character reaches the builder, which says why.
            options.quote = value(CopyField::Quote);
            options.escape = value(CopyField::Escape);
            if self.import() {
                options.force_not_null = force_columns(&text(CopyField::ForceNotNull));
                options.force_null = force_columns(&text(CopyField::ForceNull));
            }
        }
        let columns = column_list(&text(CopyField::Columns));
        let (schema, name) = (self.schema.clone(), self.table.clone());
        CopySpec {
            direction: self.direction,
            source: if self.view {
                CopySource::View {
                    schema,
                    name,
                    columns,
                }
            } else {
                CopySource::Table {
                    schema,
                    name,
                    columns,
                }
            },
            options,
        }
    }

    /// The exact statement, or why it cannot run. An empty path cannot run.
    pub fn statement(&self, text: impl Fn(CopyField) -> String) -> Result<String, String> {
        if text(CopyField::Path).trim().is_empty() {
            return Err("Name the file.".into());
        }
        self.spec(&text).render(self.version)
    }
}

/// Names separated by commas. Blanks are dropped.
fn column_list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect()
}

/// A `FORCE_*` field: `*` is every column, empty is none.
fn force_columns(text: &str) -> ForceColumns {
    match text.trim() {
        "" => ForceColumns::None,
        "*" => ForceColumns::All,
        t => ForceColumns::Columns(column_list(t)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(direction: CopyDirection, version: &str) -> CopyDialog {
        CopyDialog::new(
            DbConnId::generate(),
            None,
            direction,
            "public".into(),
            "orders".into(),
            PgVersion::from_server_version(version),
        )
    }

    #[test]
    fn the_footer_follows_the_fields() {
        let d = dialog(CopyDirection::Export, "16.2");
        let text = |f: CopyField| match f {
            CopyField::Path => "out.csv".to_string(),
            CopyField::Columns => " id, total ,".to_string(),
            CopyField::Null => "NULL".to_string(),
            _ => String::new(),
        };
        assert_eq!(
            d.statement(text).unwrap(),
            "COPY public.orders (id, total) TO STDOUT (FORMAT csv, HEADER true, NULL 'NULL')"
        );
        assert_eq!(d.default_path(), "orders.csv");
        assert!(d.statement(|_| String::new()).is_err(), "no file, no run");
    }

    #[test]
    fn binary_drops_what_it_cannot_take() {
        let mut d = dialog(CopyDirection::Import, "17.0");
        d.options.on_error_ignore = true;
        d.set_format(CopyFormat::Binary);
        let text = |f: CopyField| match f {
            CopyField::Path => "in.bin".to_string(),
            CopyField::Null => "x".to_string(),
            _ => String::new(),
        };
        assert_eq!(
            d.statement(text).unwrap(),
            "COPY public.orders FROM STDIN (FORMAT binary)"
        );
    }

    #[test]
    fn a_reject_limit_needs_a_number() {
        let mut d = dialog(CopyDirection::Import, "18.0");
        d.options.on_error_ignore = true;
        let text = |f: CopyField| match f {
            CopyField::Path => "in.csv".to_string(),
            CopyField::RejectLimit => "ten".to_string(),
            _ => String::new(),
        };
        assert!(d.statement(text).unwrap_err().contains("REJECT_LIMIT"));
    }

    #[test]
    fn text_before_15_drops_the_header() {
        let text = |f: CopyField| match f {
            CopyField::Path => "out.txt".to_string(),
            _ => String::new(),
        };
        let mut d = dialog(CopyDirection::Export, "14.9");
        d.set_format(CopyFormat::Text);
        assert!(!d.options.header);
        assert!(d.statement(text).is_ok());
        let mut d = dialog(CopyDirection::Export, "15.0");
        d.set_format(CopyFormat::Text);
        assert!(d.options.header);
    }

    #[test]
    fn csv_takes_quote_escape_and_the_force_lists() {
        let d = dialog(CopyDirection::Import, "17.0");
        let text = |f: CopyField| match f {
            CopyField::Path => "in.csv".to_string(),
            CopyField::Quote => "'".to_string(),
            CopyField::Escape => "\"".to_string(),
            CopyField::ForceNotNull => "a, b".to_string(),
            CopyField::ForceNull => "*".to_string(),
            _ => String::new(),
        };
        assert_eq!(
            d.statement(text).unwrap(),
            "COPY public.orders FROM STDIN (FORMAT csv, HEADER true, QUOTE '''', ESCAPE '\"', \
             FORCE_NOT_NULL (a, b), FORCE_NULL *)"
        );
        let mut d = dialog(CopyDirection::Import, "16.2");
        d.set_format(CopyFormat::Text);
        assert_eq!(
            d.statement(text).unwrap(),
            "COPY public.orders FROM STDIN (FORMAT text, HEADER true)",
            "text takes none of them"
        );
        assert!(
            dialog(CopyDirection::Import, "16.2")
                .statement(|f| match f {
                    CopyField::Path => "in.csv".to_string(),
                    CopyField::Quote => "ab".to_string(),
                    _ => String::new(),
                })
                .is_err(),
            "a quote is one character"
        );
    }

    #[test]
    fn a_view_exports_through_a_select_and_log_verbosity_needs_on_error() {
        let mut d = dialog(CopyDirection::Export, "16.2");
        d.view = true;
        let text = |f: CopyField| match f {
            CopyField::Path => "out.csv".to_string(),
            _ => String::new(),
        };
        assert_eq!(
            d.statement(text).unwrap(),
            "COPY (SELECT * FROM public.orders) TO STDOUT (FORMAT csv, HEADER true)"
        );
        let mut d = dialog(CopyDirection::Import, "17.0");
        d.options.log_verbosity = Some(kubiq_db::pg::copy::CopyLogVerbosity::Verbose);
        assert!(!d.statement(text).unwrap().contains("LOG_VERBOSITY"));
        d.options.on_error_ignore = true;
        assert!(
            d.statement(text)
                .unwrap()
                .ends_with("ON_ERROR ignore, LOG_VERBOSITY verbose)")
        );
    }

    #[test]
    fn the_default_path_follows_the_format_and_stays_in_the_folder() {
        let mut d = dialog(CopyDirection::Export, "16.2");
        d.table = "a/b\\c".into();
        assert_eq!(d.default_path(), "a_b_c.csv");
        d.set_format(CopyFormat::Binary);
        assert_eq!(d.default_path(), "a_b_c.bin");
    }
}
