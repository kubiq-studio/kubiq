//! The table privilege letters of an `aclitem` and their keywords.

/// The table privileges of every server, in the order `GRANT` lists them and the Privileges tab
/// draws them. PostgreSQL 17 adds `MAINTAIN` ([`TABLE_PRIVILEGES_17`]).
pub const TABLE_PRIVILEGES: [&str; 7] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
];

/// The table privileges of PostgreSQL 17 and later: [`TABLE_PRIVILEGES`], then `MAINTAIN`.
pub const TABLE_PRIVILEGES_17: [&str; 8] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
    "MAINTAIN",
];

/// The table privileges a server has. `maintain` is true from PostgreSQL 17 on
/// (`TableGeneral::maintain`).
pub fn table_privileges(maintain: bool) -> &'static [&'static str] {
    if maintain {
        &TABLE_PRIVILEGES_17
    } else {
        &TABLE_PRIVILEGES
    }
}

/// The keyword of one `aclitem` letter (`r` is `SELECT`, `a` is `INSERT`, and so on).
pub fn keyword(letter: char) -> Option<&'static str> {
    Some(match letter {
        'r' => "SELECT",
        'a' => "INSERT",
        'w' => "UPDATE",
        'd' => "DELETE",
        'D' => "TRUNCATE",
        'x' => "REFERENCES",
        't' => "TRIGGER",
        'm' => "MAINTAIN",
        _ => return None,
    })
}

/// The database privileges, in `GRANT` order.
pub const DATABASE_PRIVILEGES: [&str; 3] = ["CREATE", "CONNECT", "TEMPORARY"];
/// The schema privileges.
pub const SCHEMA_PRIVILEGES: [&str; 2] = ["USAGE", "CREATE"];
/// The sequence privileges.
pub const SEQUENCE_PRIVILEGES: [&str; 3] = ["USAGE", "SELECT", "UPDATE"];
/// The function and procedure privileges.
pub const FUNCTION_PRIVILEGES: [&str; 1] = ["EXECUTE"];

/// The position of a keyword in `all`. Unknown keywords sort last.
pub fn rank_in(all: &[&str], keyword: &str) -> usize {
    all.iter().position(|k| *k == keyword).unwrap_or(all.len())
}

/// The position of a keyword in [`TABLE_PRIVILEGES_17`]. Unknown keywords sort last.
pub fn rank(keyword: &str) -> usize {
    rank_in(&TABLE_PRIVILEGES_17, keyword)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_map_to_keywords() {
        let all: Vec<_> = "rawdDxtm".chars().filter_map(keyword).collect();
        assert_eq!(all, TABLE_PRIVILEGES_17);
        assert_eq!(keyword('U'), None);
    }

    #[test]
    fn maintain_is_only_in_the_17_set() {
        assert_eq!(table_privileges(false), TABLE_PRIVILEGES);
        assert_eq!(table_privileges(true).last(), Some(&"MAINTAIN"));
    }

    #[test]
    fn rank_follows_the_grant_order() {
        assert!(rank("SELECT") < rank("TRIGGER"));
        assert!(rank("TRIGGER") < rank("MAINTAIN"));
        assert_eq!(rank("USAGE"), 8);
    }
}
