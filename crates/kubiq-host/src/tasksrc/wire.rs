//! The requests of a project provider, and what a refused one means.
//!
//! [`Wire`] is the one seam between a provider and a socket. A test puts a script behind it, so
//! the method, the address and the body of every request are checked with no network. [`Net`] is
//! the only implementation that leaves this process.
//!
//! [`Answer::json`] turns a refused answer into a [`Refusal`], in one table for every provider.
//! The words are the provider's own. A request and its headers never reach an error, because they
//! hold the token.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::sync::Mutex;

use kubiq_proto::providers::Refusal;
use serde_json::Value;

use crate::connectors::{http, tls};

/// The largest answer that is read. A page of a hundred files with their patches is far below it.
const MAX_ANSWER: u64 = 32 * 1024 * 1024;

/// The name that a provider sees. GitHub refuses a request with none.
pub const USER_AGENT: &str = concat!("kubiq/", env!("CARGO_PKG_VERSION"));

/// One request, already addressed and encoded.
#[derive(Clone)]
pub struct Call {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<Vec<u8>>,
}

/// One answer. A refused request has one too.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub status: u16,
    /// By lowercase name.
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Send one request. The error is only for a request that got no answer.
pub trait Wire: Send + Sync {
    /// `pin` is the certificate that the user vouched for at this origin.
    fn send(&self, pin: Option<&str>, call: Call) -> Result<Answer, Refusal>;
}

/// The network.
///
/// The connections of one agent are reused, because one pull request takes ten requests. An agent
/// belongs to one pin, so a certificate that was vouched for now has effect on the next request.
#[derive(Default)]
pub struct Net {
    agents: Mutex<HashMap<Option<String>, (ureq::Agent, tls::Seen)>>,
}

impl Wire for Net {
    fn send(&self, pin: Option<&str>, call: Call) -> Result<Answer, Refusal> {
        let (agent, seen) = self
            .agents
            .lock()
            .unwrap_or_else(|held| held.into_inner())
            .entry(pin.map(str::to_string))
            .or_insert_with(|| {
                let seen = tls::seen();
                (http::agent(pin, &seen), seen)
            })
            .clone();
        let mut request = agent.request(call.method, &call.url);
        for (name, value) in &call.headers {
            request = request.set(name, value);
        }
        let response = match call.body {
            Some(body) => request.send_bytes(&body),
            None => request.call(),
        };
        let response = match response {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(error)) => {
                return Err(Refusal::Unreachable(match tls::lock(&seen).take() {
                    Some(_) => "The certificate of the server is not trusted. Test the \
                                connection to look at it."
                        .into(),
                    // The kind, and not the whole error: that one has the address with its query.
                    None => format!("There is no answer: {}.", error.kind()),
                }));
            }
        };
        let mut answer = Answer {
            status: response.status(),
            ..Answer::default()
        };
        for name in response.headers_names() {
            if let Some(value) = response.header(&name) {
                answer
                    .headers
                    .insert(name.to_ascii_lowercase(), value.to_string());
            }
        }
        response
            .into_reader()
            .take(MAX_ANSWER)
            .read_to_end(&mut answer.body)
            .map_err(|error| Refusal::Unreachable(format!("The answer broke off: {error}.")))?;
        Ok(answer)
    }
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Whether the server sent the request to another address. Nothing follows it.
    pub fn redirects(&self) -> bool {
        (300..400).contains(&self.status)
    }

    /// The JSON of a good answer, or why it is refused. An empty body is `null`.
    pub fn json(&self) -> Result<Value, Refusal> {
        if !self.ok() {
            return Err(self.refusal());
        }
        if self.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&self.body)
            .map_err(|_| Refusal::Other("The provider sent an answer that is not JSON.".into()))
    }

    /// What this status means. Only a 403 is [`Refusal::Denied`], because the host learns a lost
    /// right from it. A 400, a 405 and a 422 are about this one request.
    pub fn refusal(&self) -> Refusal {
        let note = self.words();
        match self.status {
            _ if self.redirects() => Refusal::Other(http::REDIRECTED.into()),
            401 => Refusal::Auth(note),
            403 | 429 => match self.wait() {
                None if self.status == 403 => Refusal::Denied(note),
                wait => Refusal::Slow {
                    note,
                    after: wait.flatten(),
                },
            },
            404 | 410 => Refusal::Missing(note),
            409 | 412 => Refusal::Conflict(note),
            500..=599 => Refusal::Unreachable(note),
            _ => Refusal::Other(note),
        }
    }

    /// Whether the answer asks to wait, and for how many seconds when it says so.
    fn wait(&self) -> Option<Option<u64>> {
        let number = |name: &str| self.headers.get(name)?.trim().parse::<u64>().ok();
        if let Some(seconds) = number("retry-after") {
            return Some(Some(seconds));
        }
        if number("x-ratelimit-remaining") == Some(0) {
            let now = chrono::Utc::now().timestamp().max(0) as u64;
            return Some(number("x-ratelimit-reset").map(|at| at.saturating_sub(now)));
        }
        self.words()
            .to_ascii_lowercase()
            .contains("rate limit")
            .then_some(None)
    }

    /// The provider's own words, on one line.
    fn words(&self) -> String {
        let raw = String::from_utf8_lossy(&self.body);
        let body = serde_json::from_slice::<Value>(&self.body).unwrap_or(Value::Null);
        let mut words = match body.get("message").and_then(Value::as_str) {
            Some(message) => message.trim().to_string(),
            // A page of a proxy says nothing that a person can use.
            None if raw.trim_start().starts_with('<') => String::new(),
            None => raw.trim().to_string(),
        };
        // `Validation Failed` alone does not say what failed. The list beside it does.
        for error in body
            .get("errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let field = |key: &str| error.get(key).and_then(Value::as_str);
            let detail = error
                .as_str()
                .or_else(|| field("message"))
                .map(str::to_string)
                .or_else(|| Some(format!("{}: {}", field("field")?, field("code")?)));
            if let Some(detail) = detail {
                words = format!("{}: {detail}", words.trim_end_matches('.'));
            }
        }
        let words: String = words.chars().take(400).collect();
        if words.is_empty() {
            format!("The provider answered HTTP {}.", self.status)
        } else {
            words
        }
    }
}

/// Percent-encode one path segment or one query value.
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The host and the path of a git remote address: `https://host/a/b.git`, `ssh://git@host/a/b`
/// and `git@host:a/b.git`. The path has no slash at its ends and no `.git`. Both are lowercase:
/// no forge here has two repositories that differ in case only.
pub fn remote_parts(remote: &str) -> Option<(String, String)> {
    let remote = remote.trim();
    let (host, path) = match remote.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => remote.split_once(':')?,
    };
    let host = host.rsplit('@').next()?.split(':').next()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && !path.is_empty())
        .then(|| (host.to_ascii_lowercase(), path.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, headers: &[(&str, &str)], body: &str) -> Answer {
        Answer {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_status_becomes_one_refusal_with_the_providers_words() {
        let said = r#"{"message":"No"}"#;
        let of = |status| answer(status, &[], said).refusal();
        assert_eq!(of(401), Refusal::Auth("No".into()));
        assert_eq!(of(403), Refusal::Denied("No".into()));
        assert_eq!(of(404), Refusal::Missing("No".into()));
        assert_eq!(of(409), Refusal::Conflict("No".into()));
        assert_eq!(of(412), Refusal::Conflict("No".into()));
        for status in [400, 405, 422] {
            assert_eq!(of(status), Refusal::Other("No".into()));
        }
        assert!(matches!(of(502), Refusal::Unreachable(_)));
        assert!(matches!(of(429), Refusal::Slow { after: None, .. }));
    }

    #[test]
    fn a_403_for_the_rate_is_a_wait_and_not_a_denial() {
        let slow = answer(403, &[("retry-after", "30")], "{}").refusal();
        assert!(matches!(
            slow,
            Refusal::Slow {
                after: Some(30),
                ..
            }
        ));
        let slow = answer(403, &[("x-ratelimit-remaining", "0")], "{}").refusal();
        assert!(matches!(slow, Refusal::Slow { .. }));
        let left = answer(403, &[("x-ratelimit-remaining", "12")], "{}").refusal();
        assert!(matches!(left, Refusal::Denied(_)));
        let second = r#"{"message":"You have exceeded a secondary rate limit."}"#;
        assert!(matches!(
            answer(403, &[], second).refusal(),
            Refusal::Slow { .. }
        ));
    }

    #[test]
    fn a_validation_error_says_what_failed() {
        let body = r#"{"message":"Validation Failed","errors":[{"message":"A pull request already exists for acme:x."}]}"#;
        assert_eq!(
            answer(422, &[], body).refusal(),
            Refusal::Other("Validation Failed: A pull request already exists for acme:x.".into())
        );
    }

    #[test]
    fn every_form_of_a_remote_names_the_same_repository() {
        for remote in [
            "https://github.com/Acme/Shop.git",
            "https://ada@github.com/acme/shop/",
            "git@github.com:acme/shop.git",
            "ssh://git@github.com:22/acme/shop",
        ] {
            assert_eq!(
                remote_parts(remote),
                Some(("github.com".into(), "acme/shop".into())),
                "{remote}"
            );
        }
        assert_eq!(remote_parts("/srv/git/shop"), None);
    }
}
