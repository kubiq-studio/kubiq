//! The table privilege letters of an `aclitem` and their keywords.

/// The table privileges, in the order `GRANT` lists them and the Privileges tab draws them.
pub const TABLE_PRIVILEGES: [&str; 7] = [
    "SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE", "REFERENCES", "TRIGGER",
];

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
        _ => return None,
    })
}

/// The position of a keyword in [`TABLE_PRIVILEGES`]. Unknown keywords sort last.
pub fn rank(keyword: &str) -> usize {
    TABLE_PRIVILEGES
        .iter()
        .position(|k| *k == keyword)
        .unwrap_or(TABLE_PRIVILEGES.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_map_to_keywords() {
        let all: Vec<_> = "rawdDxt".chars().filter_map(keyword).collect();
        assert_eq!(all, TABLE_PRIVILEGES);
        assert_eq!(keyword('U'), None);
    }

    #[test]
    fn rank_follows_the_grant_order() {
        assert!(rank("SELECT") < rank("TRIGGER"));
        assert_eq!(rank("USAGE"), 7);
    }
}
