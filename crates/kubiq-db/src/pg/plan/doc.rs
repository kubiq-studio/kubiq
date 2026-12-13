//! The `*.pgplan.md` document (`inbox-postgres-advanced.md` §11.7): a Markdown file whose
//! fenced `pgplan` block holds a plan verbatim, in its original format, with an optional `sql`
//! block for the statement. Findings are never stored: they are computed when the file opens.
//!
//! ````markdown
//! ---
//! kind: pgplan
//! format: json
//! captured: 2026-12-12T10:42:00Z
//! source: kubiq
//! connection: prod-db
//! database: shop
//! options: [analyze, buffers]
//! title: orders by customer
//! ---
//!
//! # orders by customer
//!
//! ```sql
//! SELECT …
//! ```
//!
//! ```pgplan
//! [ { "Plan": { … } } ]
//! ```
//! ````

use super::read::Format;

/// The suffix that makes a Markdown file a plan document.
pub const SUFFIX: &str = ".pgplan.md";

/// Whether a path names a plan document.
pub fn is_plan_doc(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(SUFFIX)
}

/// The front matter a plan document is written with. Empty fields are left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    pub format: Option<Format>,
    /// UTC, `2026-12-12T10:42:00Z`.
    pub captured: String,
    /// `kubiq` or `paste`.
    pub source: String,
    /// A connection name only: never a password or a connection string.
    pub connection: Option<String>,
    pub database: Option<String>,
    pub server_version: Option<u32>,
    pub options: Vec<String>,
}

/// One `pgplan` block, with the `###` heading above it, if any.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocPlan {
    pub heading: Option<String>,
    pub raw: String,
}

/// A plan document, read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanDoc {
    /// The front matter's `title`, else the first `#` heading.
    pub title: Option<String>,
    pub format: Option<Format>,
    pub connection: Option<String>,
    pub database: Option<String>,
    /// The first `sql` block.
    pub sql: Option<String>,
    pub plans: Vec<DocPlan>,
}

/// A fence longer than every backtick run in `body`.
fn fence(body: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in body.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    "`".repeat((longest + 1).max(3))
}

fn block(out: &mut String, info: &str, body: &str) {
    let f = fence(body);
    out.push_str(&format!(
        "{f}{info}\n{}\n{f}\n",
        body.trim_end_matches('\n')
    ));
}

/// Write a plan document. `raw` is the plan as it came; nothing is converted.
pub fn write(meta: &Meta, sql: Option<&str>, raw: &str) -> String {
    let one_line = |s: &str| s.replace(['\n', '\r'], " ");
    let mut out = String::from("---\nkind: pgplan\n");
    if let Some(f) = meta.format {
        out.push_str(&format!("format: {}\n", f.name()));
    }
    if !meta.captured.is_empty() {
        out.push_str(&format!("captured: {}\n", meta.captured));
    }
    if !meta.source.is_empty() {
        out.push_str(&format!("source: {}\n", meta.source));
    }
    if let Some(c) = &meta.connection {
        out.push_str(&format!("connection: {}\n", one_line(c)));
    }
    if let Some(d) = &meta.database {
        out.push_str(&format!("database: {}\n", one_line(d)));
    }
    if let Some(v) = meta.server_version {
        out.push_str(&format!("server_version: {v}\n"));
    }
    if !meta.options.is_empty() {
        out.push_str(&format!("options: [{}]\n", meta.options.join(", ")));
    }
    let title = one_line(meta.title.trim());
    if !title.is_empty() {
        out.push_str(&format!("title: {title}\n"));
    }
    out.push_str("---\n\n");
    if !title.is_empty() {
        out.push_str(&format!("# {title}\n\n"));
    }
    if let Some(sql) = sql.map(str::trim).filter(|s| !s.is_empty()) {
        block(&mut out, "sql", sql);
        out.push('\n');
    }
    block(&mut out, "pgplan", raw.trim());
    out
}

/// Read a plan document. A document without a `pgplan` block reads with no plans.
pub fn read(text: &str) -> PlanDoc {
    let mut doc = PlanDoc::default();
    let mut lines = text.lines().peekable();
    if lines.peek().map(|l| l.trim_end()) == Some("---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim_end() == "---" {
                break;
            }
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            // The value is the rest of the line, as `write` puts it: a `#` in a title is text,
            // not a comment.
            let v = v.trim().to_string();
            match k.trim() {
                "title" if !v.is_empty() => doc.title = Some(v),
                "format" => doc.format = Format::from_name(&v),
                "connection" if !v.is_empty() => doc.connection = Some(v),
                "database" if !v.is_empty() => doc.database = Some(v),
                _ => {}
            }
        }
    }
    let mut heading: Option<String> = None;
    let mut open: Option<(String, String, Vec<&str>)> = None; // (fence, info, body)
    for line in lines {
        if let Some((f, info, body)) = &mut open {
            let t = line.trim_start();
            if t.starts_with(f.as_str()) && t.trim_end().chars().all(|c| c == '`') {
                let body = body.join("\n");
                match info.as_str() {
                    "sql" if doc.sql.is_none() => doc.sql = Some(body),
                    "pgplan" => doc.plans.push(DocPlan {
                        heading: heading.take(),
                        raw: body,
                    }),
                    _ => {}
                }
                open = None;
            } else {
                body.push(line);
            }
            continue;
        }
        let t = line.trim_start();
        let ticks = t.chars().take_while(|c| *c == '`').count();
        if ticks >= 3 {
            let info = t[ticks..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            open = Some(("`".repeat(ticks), info, Vec::new()));
        } else if let Some(h) = t.strip_prefix("### ") {
            heading = Some(h.trim().to_string());
        } else if let Some(h) = t.strip_prefix("# ")
            && doc.title.is_none()
        {
            doc.title = Some(h.trim().to_string());
        }
    }
    doc
}

/// A file name from a title: `orders by customer` → `orders-by-customer.pgplan.md`.
pub fn file_name(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.chars().count() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    format!("{}{SUFFIX}", if slug.is_empty() { "plan" } else { slug })
}

/// A UTC time in seconds since 1970 as `2026-12-12T10:42:00Z`.
pub fn timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}
