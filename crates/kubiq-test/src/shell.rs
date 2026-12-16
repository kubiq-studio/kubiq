//! POSIX shell quoting for the command lines an adapter builds.

/// Quote one word for a POSIX shell. A plain safe word stays as it is.
pub fn quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quote each word and join them with a space.
pub fn join(args: &[&str]) -> String {
    args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_stay() {
        assert_eq!(quote("tests/test_a.py::T::t"), "tests/test_a.py::T::t");
        assert_eq!(quote("--junitxml=/tmp/r.xml"), "--junitxml=/tmp/r.xml");
    }

    #[test]
    fn unsafe_words_are_quoted() {
        assert_eq!(quote(""), "''");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote("^T$"), "'^T$'");
        assert_eq!(quote("t[1]"), "'t[1]'");
    }

    #[test]
    fn join_quotes_each() {
        assert_eq!(join(&["go", "test", "-run", "^A$"]), "go test -run '^A$'");
    }
}
