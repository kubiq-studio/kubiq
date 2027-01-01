//! A small HTML reader: what a notebook's `text/html` output is read with. It makes tokens, and
//! never a page. A script or a style is one [`Token::Raw`], which nothing runs.

/// One piece of an HTML text, in order. Comments and declarations are left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token<'a> {
    /// The text between two tags, with its entities still written.
    Text(&'a str),
    /// An opening tag: its name in lower case and its attributes as written.
    Open(String, &'a str),
    Close(String),
    /// The content of a `script`, `style`, `template`, `textarea` or `title` element.
    Raw(&'static str, &'a str),
}

const RAW: &[&str] = &["script", "style", "template", "textarea", "title"];

/// The tokens of `html`. Malformed markup gives fewer tokens or a text, never an error.
pub fn tokens(html: &str) -> Tokens<'_> {
    Tokens {
        rest: html,
        raw: None,
    }
}

pub struct Tokens<'a> {
    rest: &'a str,
    raw: Option<&'static str>,
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            if let Some(name) = self.raw.take() {
                let end = find_close(self.rest, name).unwrap_or(self.rest.len());
                let (body, rest) = self.rest.split_at(end);
                self.rest = rest;
                return Some(Token::Raw(name, body));
            }
            if self.rest.is_empty() {
                return None;
            }
            if !is_markup(self.rest) {
                // The next `<` that starts markup ends the text.
                let end = self
                    .rest
                    .match_indices('<')
                    .map(|(at, _)| at)
                    .find(|at| is_markup(&self.rest[*at..]))
                    .unwrap_or(self.rest.len());
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                return Some(Token::Text(text));
            }
            if let Some(comment) = self.rest.strip_prefix("<!--") {
                self.rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
                continue;
            }
            let end = tag_end(self.rest);
            let tag = &self.rest[1..end];
            self.rest = self.rest.get(end + 1..).unwrap_or("");
            if tag.starts_with(['!', '?']) {
                continue;
            }
            let (closing, tag) = match tag.strip_prefix('/') {
                Some(tag) => (true, tag),
                None => (false, tag),
            };
            let cut = tag
                .find(|c: char| c.is_ascii_whitespace() || c == '/')
                .unwrap_or(tag.len());
            let name = tag[..cut].to_ascii_lowercase();
            if closing {
                return Some(Token::Close(name));
            }
            self.raw = RAW.iter().copied().find(|raw| *raw == name);
            return Some(Token::Open(name, &tag[cut..]));
        }
    }
}

/// Whether `text` starts with `<` and something that makes it markup: `a < b` is a text.
fn is_markup(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next() == Some('<')
        && match chars.next() {
            Some('/') => chars.next().is_some_and(|c| c.is_ascii_alphabetic()),
            Some(c) => c.is_ascii_alphabetic() || c == '!' || c == '?',
            None => false,
        }
}

/// Where the tag that `text` starts with ends: its `>`, outside quotes.
fn tag_end(text: &str) -> usize {
    let mut quote = None;
    for (at, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            (None, b'>') => return at,
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            _ => {}
        }
    }
    text.len()
}

fn find_close(text: &str, name: &str) -> Option<usize> {
    text.match_indices("</").map(|(at, _)| at).find(|at| {
        let tail = &text.as_bytes()[at + 2..];
        tail.len() >= name.len() && tail[..name.len()].eq_ignore_ascii_case(name.as_bytes())
    })
}

/// The value of one attribute in an [`Token::Open`]'s attributes, its entities read.
pub fn attribute(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        let (found, tail) = rest.split_at(end);
        let tail = tail.trim_start();
        let (value, tail) = match tail.strip_prefix('=').map(str::trim_start) {
            None => ("", tail),
            Some(tail) => match tail.chars().next() {
                Some(quote @ ('"' | '\'')) => {
                    tail[1..].split_once(quote).unwrap_or((&tail[1..], ""))
                }
                _ => tail.split_at(
                    tail.find(|c: char| c.is_ascii_whitespace())
                        .unwrap_or(tail.len()),
                ),
            },
        };
        if found.eq_ignore_ascii_case(name) {
            return Some(decode(value));
        }
        let next = tail.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        // `=` with no name before it: skip it, so that the loop always moves.
        rest = if next.len() == rest.len() {
            let mut chars = next.chars();
            chars.next();
            chars.as_str()
        } else {
            next
        };
    }
    None
}

/// `text` with its entities read. An unknown entity stays as written.
pub fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // The longest name here is short, so a stray `&` costs a few bytes of search.
        let end = rest
            .bytes()
            .take(12)
            .position(|b| b == b';')
            .filter(|end| *end > 1);
        match end.and_then(|end| entity(&rest[1..end]).map(|c| (c, end))) {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return Some(
            char::from_u32(code)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{FFFD}'),
        );
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "times" => '×',
        "divide" => '÷',
        "hellip" => '…',
        "vellip" => '⋮',
        "mdash" => '—',
        "ndash" => '–',
        "minus" => '−',
        "middot" => '·',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "deg" => '°',
        "plusmn" => '±',
        "micro" => 'µ',
        "para" => '¶',
        "sect" => '§',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "infin" => '∞',
        "ne" => '≠',
        "le" => '≤',
        "ge" => '≥',
        "asymp" => '≈',
        "alpha" => 'α',
        "beta" => 'β',
        "gamma" => 'γ',
        "delta" => 'δ',
        "lambda" => 'λ',
        "mu" => 'μ',
        "pi" => 'π',
        "rho" => 'ρ',
        "sigma" => 'σ',
        "chi" => 'χ',
        "sup2" => '²',
        "sup3" => '³',
        "frac12" => '½',
        _ => return None,
    })
}

/// The elements that start a line of their own.
const BLOCKS: &[&str] = &[
    "p",
    "div",
    "li",
    "ul",
    "ol",
    "dl",
    "dt",
    "dd",
    "tr",
    "table",
    "caption",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "blockquote",
    "section",
    "article",
    "header",
    "footer",
    "details",
    "summary",
    "hr",
    "figure",
    "figcaption",
];

/// The text of an HTML document as a person reads it: no markup, no script and no style.
pub fn text(html: &str) -> String {
    let mut out = String::new();
    let mut pre = 0usize;
    for token in tokens(html) {
        match token {
            Token::Text(text) => {
                let text = decode(text);
                if pre > 0 {
                    out.push_str(&text);
                    continue;
                }
                for c in text.chars() {
                    // A no-break space is text. Any other run of blanks is one space.
                    if c.is_ascii_whitespace() {
                        if !out.is_empty() && !out.ends_with([' ', '\n', '\t']) {
                            out.push(' ');
                        }
                    } else {
                        out.push(c);
                    }
                }
            }
            Token::Open(name, _) | Token::Close(name) if name == "br" => line(&mut out, true),
            Token::Open(name, _) => {
                if BLOCKS.contains(&name.as_str()) {
                    line(&mut out, false);
                }
                match name.as_str() {
                    "pre" => pre += 1,
                    "li" => out.push_str("• "),
                    "td" | "th" if !out.is_empty() && !out.ends_with('\n') => out.push('\t'),
                    _ => {}
                }
            }
            Token::Close(name) => {
                if name == "pre" {
                    pre = pre.saturating_sub(1);
                }
                if BLOCKS.contains(&name.as_str()) {
                    line(&mut out, false);
                }
            }
            Token::Raw(..) => {}
        }
    }
    let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_string()
}

fn line(out: &mut String, always: bool) {
    while out.ends_with(' ') {
        out.pop();
    }
    if always || !(out.is_empty() || out.ends_with('\n')) {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_of_ordinary_markup() {
        let got: Vec<Token> = tokens("a<b class='x>y'>c</b><!-- <i> --><br/>1 < 2").collect();
        assert_eq!(
            got,
            vec![
                Token::Text("a"),
                Token::Open("b".into(), " class='x>y'"),
                Token::Text("c"),
                Token::Close("b".into()),
                Token::Open("br".into(), "/"),
                Token::Text("1 < 2"),
            ]
        );
    }

    #[test]
    fn a_script_is_one_piece() {
        let got: Vec<Token> = tokens("<script>if (a<b) '</div>'</SCRIPT>x").collect();
        assert_eq!(got[1], Token::Raw("script", "if (a<b) '</div>'"));
        assert_eq!(got.last(), Some(&Token::Text("x")));
    }

    #[test]
    fn attributes() {
        let attrs = r#" colspan="2" halign=left data-x='a &amp; b' disabled"#;
        assert_eq!(attribute(attrs, "colspan").as_deref(), Some("2"));
        assert_eq!(attribute(attrs, "halign").as_deref(), Some("left"));
        assert_eq!(attribute(attrs, "data-x").as_deref(), Some("a & b"));
        assert_eq!(attribute(attrs, "disabled").as_deref(), Some(""));
        assert_eq!(attribute(attrs, "span"), None);
        assert_eq!(attribute("= = \"", "span"), None);
    }

    #[test]
    fn entities() {
        assert_eq!(
            decode("a &amp; b &lt;c&gt; &#233;&#x41; &nope; & &;"),
            "a & b <c> éA &nope; & &;"
        );
        assert_eq!(decode("&#1114112;"), "\u{FFFD}");
    }

    #[test]
    fn text_of_a_page() {
        let html = "<style>p{}</style><h1>Title</h1>\n <p>One <b>two</b>\n three<br>four</p><ul><li>x</li><li>y</li></ul>";
        assert_eq!(text(html), "Title\nOne two three\nfour\n• x\n• y");
        assert_eq!(text("<pre>a\n  b</pre>"), "a\n  b");
    }

    /// Every prefix, and every text with one byte gone, gives an answer.
    #[test]
    fn malformed_markup_never_panics() {
        let html = "<div a='é'><!-- x --><table><tr><td colspan=\"2\">é &amp; <b>x</b></td></tr></table><script>a</script></div>";
        for (at, _) in html.char_indices() {
            let _ = text(&html[..at]);
            let _ = text(&html[at..]);
            for token in tokens(&html[at..]) {
                if let Token::Open(_, attrs) = token {
                    attribute(attrs, "colspan");
                }
            }
        }
    }
}
