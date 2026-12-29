//! The addresses that a press of the user opens in a browser (`D346`).
//!
//! `links.open` of the script, a link in a text and an `<a>` of a page end here. Kubiq then shows the
//! address and the user selects the browser, so this module only says what is an address.

/// The longest address, in bytes.
pub const URL_CAP: usize = 8 << 10;

/// `url` when it is a plain web address: `http` or `https`, with a host and no user name. Only
/// printable ASCII, so the user reads in the dialog what opens.
pub fn clean(url: &str) -> Option<&str> {
    let url = url.trim();
    if url.len() > URL_CAP || !url.bytes().all(|b| b.is_ascii_graphic()) || url.contains('\\') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !["http", "https"]
        .iter()
        .any(|s| s.eq_ignore_ascii_case(scheme))
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = !authority.is_empty() && !authority.starts_with(':');
    (host && !authority.contains('@')).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_web_address_opens() {
        for good in [
            "https://github.com/a/b/pull/1?x=1#c",
            "HTTP://localhost:3000",
            "https://a.b/@user",
            " https://a.b ",
        ] {
            assert_eq!(clean(good), Some(good.trim()), "{good}");
        }
        let long = format!("https://a.b/{}", "x".repeat(URL_CAP));
        for bad in [
            "",
            "a.b",
            "https://",
            "https:///a",
            "https://:80/",
            "https://user@a.b/",
            "https://github.com@evil.example/",
            "https:\\\\a.b",
            "https://a.b/\\@c",
            "https://a.b/ c",
            "https://a.b/\u{202e}c",
            "https://\u{430}.b/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "kubiq://./files/a",
            "mailto:a@b.c",
            &long,
        ] {
            assert_eq!(clean(bad), None, "{bad}");
        }
    }
}
