//! A curl command into a request, and a request into a curl command.

use crate::model::{Auth, Body, Pair, Param, ParamKind, Part, PartValue, RawKind, Request};
use crate::resolve::{Prepared, PreparedBody};

/// Whether a pasted text is a curl command.
pub fn is_curl(text: &str) -> bool {
    text.trim_start()
        .strip_prefix("curl")
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

/// A bash or `cmd` curl command, as a browser's *Copy as cURL* writes it. An option it does not
/// know becomes a line of [`Request::notes`].
pub fn parse(text: &str) -> Result<Request, String> {
    let text = text.trim().replace("\r\n", "\n");
    if !is_curl(&text) {
        return Err("This is not a curl command.".to_string());
    }
    // `cmd` escapes its quotes and continues a line with `^`.
    let words = if text.contains("^\"") || text.lines().any(|l| l.ends_with(" ^")) {
        cmd_words(&text)
    } else {
        bash_words(&text)?
    };
    Command::read(&words[1..])?.request()
}

fn bash_words(text: &str) -> Result<Vec<String>, String> {
    let open = || "The command has a quote with no end.".to_string();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(next) => word.get_or_insert_default().push(next),
            },
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or_else(open)? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or_else(open)? {
                        '"' => break,
                        '\\' => match chars.next().ok_or_else(open)? {
                            '\n' => {}
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or_else(open)? {
                        '\'' => break,
                        '\\' => ansi_escape(&mut chars, word).ok_or_else(open)?,
                        c => word.push(c),
                    }
                }
            }
            c if c.is_whitespace() => words.extend(word.take()),
            // The end of this command.
            ';' | '|' | '>' | '&' if word.is_none() => break,
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// One escape of a `$'…'` string, after its backslash.
fn ansi_escape(chars: &mut Chars<'_>, out: &mut String) -> Option<()> {
    let digits = |chars: &mut Chars<'_>, radix: u32, most: usize, first: Option<u32>| {
        let mut n = first;
        let mut left = most - usize::from(first.is_some());
        while left > 0
            && let Some(d) = chars.peek().and_then(|c| c.to_digit(radix))
        {
            n = Some(n.unwrap_or(0).saturating_mul(radix) + d);
            chars.next();
            left -= 1;
        }
        n
    };
    let c = chars.next()?;
    let code = match c {
        'n' => Some('\n' as u32),
        't' => Some('\t' as u32),
        'r' => Some('\r' as u32),
        'a' => Some(7),
        'b' => Some(8),
        'e' | 'E' => Some(27),
        'f' => Some(12),
        'v' => Some(11),
        '\\' | '\'' | '"' | '?' => Some(c as u32),
        'x' => digits(chars, 16, 2, None),
        'u' => digits(chars, 16, 4, None),
        'U' => digits(chars, 16, 8, None),
        '0'..='7' => digits(chars, 8, 3, c.to_digit(8)),
        _ => None,
    };
    match code.and_then(char::from_u32) {
        Some(c) => out.push(c),
        None => out.extend(['\\', c]),
    }
    Some(())
}

/// First what `cmd` does with `^`, then the way the C runtime splits a command line.
fn cmd_words(text: &str) -> Vec<String> {
    let mut line = String::with_capacity(text.len());
    let mut quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '^' if !quoted => match chars.next() {
                // The line break goes, and what follows it is taken as it is.
                Some('\n') => line.extend(chars.next()),
                Some(next) => line.push(next),
                None => {}
            },
            '"' => {
                quoted = !quoted;
                line.push(c);
            }
            c => line.push(c),
        }
    }

    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut slashes = 1;
                while chars.next_if_eq(&'\\').is_some() {
                    slashes += 1;
                }
                let word = word.get_or_insert_default();
                if chars.peek() == Some(&'"') {
                    word.extend(std::iter::repeat_n('\\', slashes / 2));
                    if slashes % 2 == 1 {
                        word.push('"');
                        chars.next();
                    }
                } else {
                    word.extend(std::iter::repeat_n('\\', slashes));
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                if quoted && chars.next_if_eq(&'"').is_some() {
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
            }
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            '&' | '|' if word.is_none() && !quoted => break,
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

#[derive(Default)]
struct Command {
    method: Option<String>,
    urls: Vec<String>,
    headers: Vec<Pair>,
    data: Vec<String>,
    data_file: Option<String>,
    form: Vec<Part>,
    user: Option<String>,
    bearer: Option<String>,
    json: bool,
    get: bool,
    head: bool,
    upload: Option<String>,
    timeout_ms: Option<u64>,
    max_redirects: Option<u32>,
    notes: Vec<String>,
}

/// Short options that take a value.
const SHORT_WITH_VALUE: &str = "XHdFubAemowxETcKrCyYzDQPthU";

fn long_name(short: char) -> &'static str {
    match short {
        'X' => "request",
        'H' => "header",
        'd' => "data",
        'F' => "form",
        'u' => "user",
        'b' => "cookie",
        'A' => "user-agent",
        'e' => "referer",
        'G' => "get",
        'I' => "head",
        'k' => "insecure",
        'L' => "location",
        'm' => "max-time",
        'o' => "output",
        'w' => "write-out",
        'x' => "proxy",
        'E' => "cert",
        'T' => "upload-file",
        'c' => "cookie-jar",
        'K' => "config",
        's' => "silent",
        'S' => "show-error",
        'v' => "verbose",
        'i' => "include",
        'f' => "fail",
        'g' => "globoff",
        'N' => "no-buffer",
        '#' => "progress-bar",
        _ => "",
    }
}

fn takes_value(long: &str) -> bool {
    matches!(
        long,
        "request"
            | "header"
            | "data"
            | "data-ascii"
            | "data-raw"
            | "data-binary"
            | "data-urlencode"
            | "json"
            | "form"
            | "form-string"
            | "user"
            | "cookie"
            | "user-agent"
            | "referer"
            | "url"
            | "oauth2-bearer"
            | "max-time"
            | "max-redirs"
            | "output"
            | "write-out"
            | "proxy"
            | "cert"
            | "key"
            | "cacert"
            | "upload-file"
            | "cookie-jar"
            | "config"
            | "connect-timeout"
            | "retry"
            | "resolve"
    )
}

/// Options that change nothing in the request.
const SILENT: &[&str] = &[
    "silent",
    "show-error",
    "verbose",
    "include",
    "fail",
    "fail-with-body",
    "globoff",
    "no-buffer",
    "progress-bar",
    "compressed",
    "location",
    "http1.1",
    "path-as-is",
];

impl Command {
    fn read(words: &[String]) -> Result<Command, String> {
        let mut out = Command::default();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            if let Some(long) = word.strip_prefix("--").filter(|l| !l.is_empty()) {
                let (name, inline) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (long, None),
                };
                let value = if takes_value(name) {
                    match inline.or_else(|| words.next().cloned()) {
                        Some(value) => value,
                        None => return Err(format!("The option --{name} has no value.")),
                    }
                } else {
                    String::new()
                };
                out.option(name, value);
            } else if let Some(cluster) = word.strip_prefix('-').filter(|c| !c.is_empty()) {
                for (at, short) in cluster.char_indices() {
                    let name = long_name(short);
                    if SHORT_WITH_VALUE.contains(short) {
                        let rest = &cluster[at + short.len_utf8()..];
                        let value = if rest.is_empty() {
                            words
                                .next()
                                .cloned()
                                .ok_or_else(|| format!("The option -{short} has no value."))?
                        } else {
                            rest.to_string()
                        };
                        if name.is_empty() {
                            out.unknown(&format!("-{short}"));
                        } else {
                            out.option(name, value);
                        }
                        break;
                    }
                    if name.is_empty() {
                        out.unknown(&format!("-{short}"));
                    } else {
                        out.option(name, String::new());
                    }
                }
            } else {
                out.urls.push(word.clone());
            }
        }
        Ok(out)
    }

    fn unknown(&mut self, option: &str) {
        self.notes
            .push(format!("Kubiq does not use the curl option {option}."));
    }

    fn header(&mut self, name: &str, value: impl Into<String>) {
        self.headers.push(Pair::new(name, value));
    }

    fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case(name))
    }

    fn option(&mut self, name: &str, value: String) {
        match name {
            "request" => self.method = Some(value),
            "url" => self.urls.push(value),
            "header" => {
                if let Some((name, value)) = value.split_once(':') {
                    // `Name:` with no value removes one of curl's own headers.
                    if !value.trim().is_empty() {
                        self.header(name.trim(), value.trim());
                    }
                } else if let Some(name) = value.strip_suffix(';') {
                    self.header(name.trim(), "");
                }
            }
            "data" | "data-ascii" | "data-binary" => match value.strip_prefix('@') {
                Some(path) => self.data_file = Some(path.to_string()),
                None => self.data.push(value),
            },
            "data-raw" => self.data.push(value),
            "json" => {
                self.json = true;
                match value.strip_prefix('@') {
                    Some(path) => self.data_file = Some(path.to_string()),
                    None => self.data.push(value),
                }
            }
            "data-urlencode" => self.urlencode(&value),
            "form" => self.form_part(&value, false),
            "form-string" => self.form_part(&value, true),
            "user" => self.user = Some(value),
            "oauth2-bearer" => self.bearer = Some(value),
            "cookie" if value.contains('=') => self.header("Cookie", value),
            "cookie" => self
                .notes
                .push("Kubiq does not read a cookie file.".to_string()),
            "user-agent" => self.header("User-Agent", value),
            "referer" => self.header("Referer", value),
            "get" => self.get = true,
            "head" => self.head = true,
            "upload-file" => self.upload = Some(value),
            "max-time" => {
                self.timeout_ms = value
                    .parse::<f64>()
                    .ok()
                    .filter(|s| *s > 0.0)
                    .map(|s| (s * 1000.0) as u64);
            }
            "max-redirs" => self.max_redirects = value.parse().ok(),
            "insecure" => self
                .notes
                .push("Kubiq does not turn certificate checks off from a request.".to_string()),
            name if SILENT.contains(&name) => {}
            name => self.unknown(&format!("--{name}")),
        }
    }

    fn urlencode(&mut self, value: &str) {
        let encode =
            |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
        let at = value.find(['=', '@']);
        match at {
            Some(at) if value.as_bytes()[at] == b'=' => {
                let (name, content) = (&value[..at], &value[at + 1..]);
                self.data.push(if name.is_empty() {
                    encode(content)
                } else {
                    format!("{name}={}", encode(content))
                });
            }
            Some(_) => self
                .notes
                .push("Kubiq does not read a file into an encoded field.".to_string()),
            None => self.data.push(encode(value)),
        }
    }

    fn form_part(&mut self, value: &str, literal: bool) {
        let Some((name, rest)) = value.split_once('=') else {
            self.notes
                .push(format!("The form field {value} has no value."));
            return;
        };
        let mut content_type = None;
        let part = if literal {
            PartValue::Text(rest.to_string())
        } else {
            let (rest, kind) = match rest.split_once(";type=") {
                Some((rest, kind)) => (rest, Some(kind)),
                None => (rest, None),
            };
            content_type = kind.map(|k| k.split(';').next().unwrap_or(k).to_string());
            match rest.strip_prefix('@') {
                Some(path) => {
                    let path = path.split(";filename=").next().unwrap_or(path);
                    PartValue::Files(vec![path.trim_matches('"').to_string()])
                }
                None => {
                    if rest.starts_with('<') {
                        self.notes
                            .push("Kubiq does not read a file into a form field.".to_string());
                    }
                    PartValue::Text(rest.to_string())
                }
            }
        };
        self.form.push(Part {
            name: name.to_string(),
            value: part,
            content_type,
            disabled: false,
        });
    }

    fn request(mut self) -> Result<Request, String> {
        let at = self
            .urls
            .iter()
            .position(|u| u.contains("://"))
            .unwrap_or(0);
        if self.urls.is_empty() {
            return Err("The command has no URL.".to_string());
        }
        let mut url = self.urls.remove(at);
        for extra in std::mem::take(&mut self.urls) {
            self.notes.push(format!(
                "The command has more than one URL. {extra} is left out."
            ));
        }

        let mut data = (!self.data.is_empty()).then(|| {
            // `--json` parts join as they are, form parts with `&`.
            self.data.join(if self.json { "" } else { "&" })
        });
        if self.get
            && let Some(data) = data.take()
        {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&data);
        }
        let has_body = data.is_some() || self.data_file.is_some() || !self.form.is_empty();
        let method = match &self.method {
            Some(method) => method.to_ascii_uppercase(),
            None if self.head => "HEAD".to_string(),
            None if self.get => "GET".to_string(),
            None if has_body => "POST".to_string(),
            None if self.upload.is_some() => "PUT".to_string(),
            None => "GET".to_string(),
        };

        if self.json {
            for name in ["Content-Type", "Accept"] {
                if !self.has_header(name) {
                    self.header(name, "application/json");
                }
            }
        }
        let content_type = self
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_ascii_lowercase());

        let body = if !self.form.is_empty() {
            // The boundary of a copied header would not match the body Kubiq builds.
            self.headers.retain(|h| {
                !(h.name.eq_ignore_ascii_case("content-type")
                    && h.value
                        .to_ascii_lowercase()
                        .starts_with("multipart/form-data"))
            });
            Body::Multipart(std::mem::take(&mut self.form))
        } else if let Some(path) = self.data_file.take().or_else(|| self.upload.take()) {
            if data.is_some() {
                self.notes
                    .push("The command mixes data and a file. The data is left out.".to_string());
            }
            Body::File {
                path,
                content_type: content_type.unwrap_or_default(),
            }
        } else {
            match data {
                Some(data) => self.text_body(data, content_type.as_deref()),
                None => Body::None,
            }
        };

        let mut auth = Auth::None;
        if let Some(at) = self.headers.iter().position(|h| {
            h.name.eq_ignore_ascii_case("authorization") && h.value.starts_with("Bearer ")
        }) {
            let header = self.headers.remove(at);
            auth = Auth::Bearer {
                token: header.value["Bearer ".len()..].trim().to_string(),
            };
        }
        if let Some(token) = self.bearer.take() {
            auth = Auth::Bearer { token };
        }
        if let Some(user) = self.user.take() {
            let (username, password) = user.split_once(':').unwrap_or((&user, ""));
            auth = Auth::Basic {
                username: username.to_string(),
                password: password.to_string(),
            };
        }

        let params = query_params(&url);
        let mut request = Request {
            name: name_of(&method, &url),
            method,
            url,
            headers: self.headers,
            params,
            body,
            auth,
            notes: self.notes,
            ..Default::default()
        };
        request.settings.timeout_ms = self.timeout_ms;
        request.settings.max_redirects = self.max_redirects;
        Ok(request)
    }

    fn text_body(&mut self, data: String, content_type: Option<&str>) -> Body {
        let raw = |kind, text| Body::Raw { kind, text };
        let looks_json = data.trim_start().starts_with(['{', '['])
            && serde_json::from_str::<serde_json::Value>(&data).is_ok();
        let form = content_type.is_none_or(|t| t.contains("x-www-form-urlencoded"));
        match content_type {
            _ if self.json => raw(RawKind::Json, data),
            Some(t) if t.contains("json") => raw(RawKind::Json, data),
            Some(t) if t.contains("xml") => raw(RawKind::Xml, data),
            Some(t) if t.contains("sparql") => raw(RawKind::Sparql, data),
            _ if form && looks_json => raw(RawKind::Json, data),
            _ if form && data.split('&').all(|p| p.contains('=')) => Body::Form(
                url::form_urlencoded::parse(data.as_bytes())
                    .map(|(name, value)| Pair::new(name, value))
                    .collect(),
            ),
            _ => {
                // curl says this type when nothing else does.
                if content_type.is_none() {
                    self.header("Content-Type", "application/x-www-form-urlencoded");
                }
                raw(RawKind::Text, data)
            }
        }
    }
}

/// The query of a URL as parameters, decoded: a send encodes them again.
fn query_params(url: &str) -> Vec<Param> {
    let url = url.split('#').next().unwrap_or(url);
    let Some((_, query)) = url.split_once('?') else {
        return Vec::new();
    };
    url::form_urlencoded::parse(query.as_bytes())
        .map(|(name, value)| Param {
            kind: ParamKind::Query,
            pair: Pair::new(name, value),
        })
        .collect()
}

/// `GET users`, from the last segment of the path, else the host.
fn name_of(method: &str, url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let url = url.split_once("://").map_or(url, |(_, rest)| rest);
    let url = url.rsplit_once('@').map_or(url, |(_, rest)| rest);
    let last = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    format!("{method} {last}")
}

fn quote(text: &str) -> String {
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        let mut out = String::from("$'");
        for c in text.chars() {
            match c {
                '\'' => out.push_str("\\'"),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('\'');
        out
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// One bash command, quoted. The caller masks or names the secrets first.
pub fn write(request: &Prepared) -> String {
    let mut first = "curl".to_string();
    let has_body = request.body != PreparedBody::Empty;
    match request.method.as_str() {
        "HEAD" if !has_body => first.push_str(" --head"),
        "GET" if !has_body => {}
        "POST" if has_body => {}
        method => first.push_str(&format!(" -X {}", quote(method))),
    }
    if request.follow_redirects {
        first.push_str(" --location");
    }
    // Brackets and braces are not patterns here.
    if request.url.contains(['[', ']', '{', '}']) {
        first.push_str(" --globoff");
    }
    first.push_str(&format!(" {}", quote(&request.url)));

    let mut lines = vec![first];
    let multipart = matches!(request.body, PreparedBody::Multipart(_));
    for (name, value) in &request.headers {
        // curl writes the boundary itself.
        if multipart && name.eq_ignore_ascii_case("content-type") {
            continue;
        }
        let line = if value.is_empty() {
            format!("{name};")
        } else {
            format!("{name}: {value}")
        };
        lines.push(format!("-H {}", quote(&line)));
    }
    match &request.body {
        PreparedBody::Empty => {}
        PreparedBody::Text(text) => lines.push(format!("--data-raw {}", quote(text))),
        PreparedBody::File(path) => {
            lines.push(format!("--data-binary {}", quote(&format!("@{path}"))));
        }
        PreparedBody::Multipart(parts) => {
            for part in parts {
                let kind = part
                    .content_type
                    .as_ref()
                    .map(|t| format!(";type={t}"))
                    .unwrap_or_default();
                match &part.value {
                    // `--form` would read a leading `@` or `<` as a file.
                    PartValue::Text(text) if kind.is_empty() => lines.push(format!(
                        "--form-string {}",
                        quote(&format!("{}={text}", part.name))
                    )),
                    PartValue::Text(text) => lines.push(format!(
                        "-F {}",
                        quote(&format!("{}={text}{kind}", part.name))
                    )),
                    PartValue::Files(files) => {
                        for file in files {
                            lines.push(format!(
                                "-F {}",
                                quote(&format!("{}=@{file}{kind}", part.name))
                            ));
                        }
                    }
                }
            }
        }
    }
    lines.join(" \\\n  ")
}
