//! The server version, as `server_version_num` gives it, and the version gates of the builders.
//!
//! A gate is the first major release that accepts an option. A builder refuses an option the
//! server lacks with an error that names the option and its gate. The interface hides it.

use serde::{Deserialize, Serialize};

/// A server version as `server_version_num` writes it: `160002` is 16.2, `90624` is 9.6.24.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PgVersion(pub u32);

impl PgVersion {
    /// The oldest version the builders write for: the parenthesised `VACUUM` options.
    pub const MIN: PgVersion = PgVersion(90000);

    /// The first release of major version `major` (`12` is 12.0, `9` is 9.0).
    pub const fn major(major: u32) -> Self {
        PgVersion(major * 10000)
    }

    /// `server_version_num` (`"160002"`).
    pub fn from_num(text: &str) -> Option<Self> {
        text.trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n >= 10000)
            .map(PgVersion)
    }

    /// `server_version` (`"16.2"`, `"16.2 (Debian 16.2-1.pgdg120+2)"`, `"9.6.24"`, `"17beta1"`).
    /// A version from 10 on has two parts, an older one three.
    pub fn from_server_version(text: &str) -> Option<Self> {
        let head: String = text
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let mut parts = head.split('.').filter(|p| !p.is_empty());
        let major: u32 = parts.next()?.parse().ok()?;
        let second: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        let third: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
        Some(match major {
            0 => return None,
            1..=9 => PgVersion(major * 10000 + second * 100 + third),
            _ => PgVersion(major * 10000 + second),
        })
    }

    /// The major version as the release notes name it: `16`, `9.6`.
    pub fn label(self) -> String {
        let major = self.0 / 10000;
        if major >= 10 {
            major.to_string()
        } else {
            format!("{major}.{}", (self.0 / 100) % 100)
        }
    }

    /// Whether this server accepts what `gate` introduced.
    pub fn has(self, gate: PgVersion) -> bool {
        self >= gate
    }
}

/// `DISABLE_PAGE_SKIPPING`.
pub const DISABLE_PAGE_SKIPPING: PgVersion = PgVersion(90600);
/// `REINDEX (VERBOSE)`.
pub const REINDEX_VERBOSE: PgVersion = PgVersion(90500);
/// The parenthesised `ANALYZE (VERBOSE)`.
pub const ANALYZE_OPTIONS: PgVersion = PgVersion::major(11);
/// `SKIP_LOCKED` of `VACUUM` and `ANALYZE`.
pub const SKIP_LOCKED: PgVersion = PgVersion::major(12);
/// `INDEX_CLEANUP ON|OFF`.
pub const INDEX_CLEANUP: PgVersion = PgVersion::major(12);
/// `TRUNCATE`.
pub const TRUNCATE: PgVersion = PgVersion::major(12);
/// `REINDEX … CONCURRENTLY`.
pub const REINDEX_CONCURRENTLY: PgVersion = PgVersion::major(12);
/// `PARALLEL n`.
pub const PARALLEL: PgVersion = PgVersion::major(13);
/// `INDEX_CLEANUP AUTO`.
pub const INDEX_CLEANUP_AUTO: PgVersion = PgVersion::major(14);
/// `PROCESS_TOAST`.
pub const PROCESS_TOAST: PgVersion = PgVersion::major(14);
/// `REINDEX (TABLESPACE t)`.
pub const REINDEX_TABLESPACE: PgVersion = PgVersion::major(14);
/// `BUFFER_USAGE_LIMIT`.
pub const BUFFER_USAGE_LIMIT: PgVersion = PgVersion::major(16);
/// `COPY (ENCODING …)`.
pub const COPY_ENCODING: PgVersion = PgVersion(90100);
/// `COPY (FORCE_NULL …)`.
pub const COPY_FORCE_NULL: PgVersion = PgVersion(90400);
/// `COPY (HEADER)` in text format.
pub const COPY_TEXT_HEADER: PgVersion = PgVersion::major(15);
/// `COPY (DEFAULT …)`.
pub const COPY_DEFAULT: PgVersion = PgVersion::major(16);
/// `COPY (ON_ERROR ignore)`.
pub const COPY_ON_ERROR: PgVersion = PgVersion::major(17);
/// `FORCE_NOT_NULL *` and `FORCE_NULL *`.
pub const COPY_FORCE_ALL: PgVersion = PgVersion::major(17);
/// `COPY (REJECT_LIMIT n)`.
pub const COPY_REJECT_LIMIT: PgVersion = PgVersion::major(18);
/// `COPY (LOG_VERBOSITY default | verbose)`.
pub const COPY_LOG_VERBOSITY: PgVersion = PgVersion::major(17);
/// `COPY (LOG_VERBOSITY silent)`.
pub const COPY_LOG_SILENT: PgVersion = PgVersion::major(18);

/// The refusal of an option the server lacks.
pub fn too_old(option: &str, gate: PgVersion, server: PgVersion) -> String {
    format!(
        "{option} needs PostgreSQL {} or later; the server is {}",
        gate.label(),
        server.label()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_version_texts_read() {
        assert_eq!(PgVersion::from_num("160002"), Some(PgVersion(160002)));
        assert_eq!(PgVersion::from_num("x"), None);
        let read = |t| PgVersion::from_server_version(t);
        assert_eq!(read("16.2"), Some(PgVersion(160002)));
        assert_eq!(
            read("16.2 (Debian 16.2-1.pgdg120+2)"),
            Some(PgVersion(160002))
        );
        assert_eq!(read("9.6.24"), Some(PgVersion(90624)));
        assert_eq!(read("17beta1"), Some(PgVersion(170000)));
        assert_eq!(read("3.45.0").map(|v| v.has(PARALLEL)), Some(false));
        assert_eq!(read(""), None);
    }

    #[test]
    fn a_gate_names_the_release() {
        assert_eq!(PgVersion(90624).label(), "9.6");
        assert_eq!(PgVersion(160002).label(), "16");
        assert!(PgVersion(140000).has(PROCESS_TOAST));
        assert!(!PgVersion(130010).has(PROCESS_TOAST));
        assert_eq!(
            too_old("PARALLEL", PARALLEL, PgVersion(120004)),
            "PARALLEL needs PostgreSQL 13 or later; the server is 12"
        );
    }
}
