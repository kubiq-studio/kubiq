//! The links to a file of the project: `kubiq://./files/src/main.ts#L12`.
//!
//! `editor.link` of the script writes one, and the interface and the pages read it. A link names a
//! file of the project that the space is in, and never another place. It opens a file in the editor
//! of Kubiq and gives nothing back, so it is no permission.

/// How each link starts.
pub const LINK: &str = "kubiq://./files/";
/// The longest path, in bytes.
pub const PATH_CAP: usize = 4 << 10;

/// A path of the project as a call may write it, `src/a.ts` or `$project/src/a.ts`, made plain.
/// `None` for a path that leaves the project.
pub fn clean(path: &str) -> Option<String> {
    let path = path.strip_prefix("$project/").unwrap_or(path);
    if path.len() > PATH_CAP || path.chars().any(char::is_control) {
        return None;
    }
    crate::paths::normalize(path).filter(|p| !p.is_empty())
}

/// The path and the line of a link. `None` for a text that is no link of this form.
pub fn parse(link: &str) -> Option<(String, Option<u32>)> {
    let rest = link.strip_prefix(LINK)?;
    let (path, line) = match rest.split_once('#') {
        Some((path, mark)) => {
            // `#L10-L20` opens at its first line.
            let mark = mark.strip_prefix('L')?;
            let first = mark.split('-').next().unwrap_or(mark);
            let line = first.parse::<u32>().ok().filter(|n| *n > 0)?;
            (path, Some(line))
        }
        None => (rest, None),
    };
    Some((clean(&decoded(path)?)?, line))
}

/// Without the percent signs. `None` when the text is not valid.
fn decoded(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let mut digit = || (bytes.next()? as char).to_digit(16);
        let (high, low) = (digit()?, digit()?);
        out.push((high * 16 + low) as u8);
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_names_a_file_of_the_project_and_nothing_else() {
        let of = |rest: &str| parse(&format!("{LINK}{rest}"));
        assert_eq!(of("src/a.ts"), Some(("src/a.ts".into(), None)));
        assert_eq!(
            of("src/a%20b.ts#L12"),
            Some(("src/a b.ts".into(), Some(12)))
        );
        assert_eq!(of("a.ts#L10-L20"), Some(("a.ts".into(), Some(10))));
        for bad in [
            "",
            "../a",
            "a/%2e%2e/%2e%2e/b",
            "/etc/passwd",
            "%2Fetc/passwd",
            "C:/a",
            "a%5Cb",
            "a%00b",
            "a%0Ab",
            "a%",
            "a%zz",
            "a#L0",
            "a#x",
        ] {
            assert_eq!(of(bad), None, "{bad}");
        }
        for other in ["https://a.com", "kubiq://p1/files/a", "src/a.ts"] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    #[test]
    fn a_path_can_start_with_the_name_of_the_project_root() {
        assert_eq!(clean("$project/./src//a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(clean("$home/a").as_deref(), Some("$home/a"));
        assert_eq!(clean("$project/../a"), None);
        assert_eq!(clean("$project/"), None);
    }
}
