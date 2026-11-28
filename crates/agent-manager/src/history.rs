//! The conversations a harness kept on disk, read back from its own session store.
//!
//! "Session" here is the library's sense: a resumable harness conversation, named by the
//! harness's own id — the token [`crate::spec::RunSpec::resume`] takes. Each harness answers
//! through [`crate::harness::Harness::list_sessions`], since only it knows where it writes and in
//! what shape.

use std::path::PathBuf;

/// One harness conversation that can be resumed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HarnessSession {
    /// The harness's own session id.
    pub id: String,
    /// Where the conversation ran.
    pub cwd: PathBuf,
    /// The harness's own title, else the first user prompt, trimmed to one line.
    pub title: Option<String>,
    /// The model of the last turn, as the harness names it.
    pub model: Option<String>,
    /// When the conversation last changed, Unix milliseconds.
    pub updated_at_ms: i64,
    /// Tokens in the context at the last turn, when the store states them.
    pub context_tokens: Option<u64>,
    /// The model's context window, when known.
    pub context_window: Option<u64>,
}

/// `text` on one line: whitespace runs become one space, then it is cut to `max` characters
/// with a trailing `…` when it was longer.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// An RFC 3339 UTC timestamp as Unix milliseconds. `None` for any other shape.
pub(crate) fn parse_rfc3339_ms(text: &str) -> Option<i64> {
    let time = crate::harness_agents::parse_rfc3339(text)?;
    let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}

/// When `path` last changed, Unix milliseconds. 0 when the file system does not say.
pub(crate) fn mtime_ms(path: &std::path::Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_collapses_and_cuts() {
        assert_eq!(one_line("  a \n b\t c ", 20), "a b c");
        assert_eq!(one_line("abcdef", 4), "abc…");
    }

    #[test]
    fn rfc3339_gives_milliseconds() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:01.500Z"), Some(1500));
        assert_eq!(parse_rfc3339_ms("nope"), None);
    }
}
