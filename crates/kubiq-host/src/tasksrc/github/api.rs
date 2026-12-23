//! The requests to GitHub: github.com, and an Enterprise server under `/api/v3`.

use kubiq_proto::connectors::ProviderId;
use kubiq_proto::providers::Refusal;
use serde_json::{Value, json};

use super::super::Identity;
use super::super::wire::{Answer, Call, USER_AGENT, Wire};
use crate::connectors::http::REDIRECTED;
use crate::connectors::providers;

/// The most pages that one list reads. A list that is longer says so.
pub const PAGES: usize = 10;

/// One identity at one GitHub, for the length of a call.
pub struct Api<'a> {
    wire: &'a dyn Wire,
    who: &'a Identity,
    rest: String,
    graphql: String,
    /// The address that a person opens, with no slash at the end.
    pub web: String,
}

impl<'a> Api<'a> {
    pub fn new(wire: &'a dyn Wire, who: &'a Identity) -> Result<Self, Refusal> {
        // A connection to `https://github.com` is the cloud, and its API is on another host.
        let instance = who
            .instance
            .as_deref()
            .filter(|_| !ProviderId::Github.in_cloud(who.instance.as_deref()));
        let bad = |_| Refusal::Auth("The server URL of this connection is not an address.".into());
        let rest = providers::api_url(ProviderId::Github, instance, "").map_err(bad)?;
        let web = providers::web_url(ProviderId::Github, instance, "").map_err(bad)?;
        Ok(Self {
            wire,
            who,
            graphql: match instance {
                Some(_) => format!("{web}/api/graphql"),
                None => format!("{rest}/graphql"),
            },
            rest,
            web,
        })
    }

    fn call(
        &self,
        method: &'static str,
        url: String,
        body: Option<&Value>,
    ) -> Result<Answer, Refusal> {
        let token = self
            .who
            .token
            .as_deref()
            .ok_or_else(|| Refusal::Auth("This GitHub connection has no token.".into()))?;
        let mut headers = vec![
            ("Accept", "application/vnd.github+json".to_string()),
            ("X-GitHub-Api-Version", "2022-11-28".to_string()),
            ("User-Agent", USER_AGENT.to_string()),
            ("Authorization", format!("Bearer {token}")),
        ];
        if body.is_some() {
            headers.push(("Content-Type", "application/json".to_string()));
        }
        self.wire.send(
            self.who.pin.as_deref(),
            Call {
                method,
                url,
                headers,
                body: body.map(|body| body.to_string().into_bytes()),
            },
        )
    }

    /// The whole answer to a GET, for a caller that reads its headers.
    pub fn answer(&self, path: &str) -> Result<Answer, Refusal> {
        self.call("GET", format!("{}{path}", self.rest), None)
    }

    pub fn get(&self, path: &str) -> Result<Value, Refusal> {
        self.read(path, &self.answer(path)?)
    }

    fn read(&self, path: &str, answer: &Answer) -> Result<Value, Refusal> {
        if answer.redirects() {
            return Err(self.moved(path));
        }
        answer.json()
    }

    /// Why GitHub has the thing at `path` at another address now: its repository has a new name, or
    /// the issue is in another repository.
    pub fn moved(&self, path: &str) -> Refusal {
        let rest = path.strip_prefix("/repos/").unwrap_or_default();
        let mut parts = rest.split(['/', '?']);
        let (Some(owner), Some(name)) = (parts.next(), parts.next()) else {
            return Refusal::Other(REDIRECTED.into());
        };
        let answer = match self.answer(&format!("/repos/{owner}/{name}")) {
            Ok(answer) if answer.redirects() => return renamed(),
            Ok(answer) => answer.json(),
            Err(why) => return why,
        };
        let repo = match answer {
            Ok(repo) => repo,
            Err(why) => return why,
        };
        let now = repo.get("full_name").and_then(Value::as_str);
        if now.is_some_and(|now| !now.eq_ignore_ascii_case(&format!("{owner}/{name}"))) {
            return renamed();
        }
        Refusal::Missing("This issue moved to another repository on GitHub.".into())
    }

    pub fn send(&self, method: &'static str, path: &str, body: &Value) -> Result<Value, Refusal> {
        let answer = self.call(method, format!("{}{path}", self.rest), Some(body))?;
        self.read(path, &answer)
    }

    /// Every row of a list, and whether there are more than were read. `key` is where the rows are
    /// in an answer that is an object.
    pub fn all(&self, path: &str, key: &str) -> Result<(Vec<Value>, bool), Refusal> {
        let joint = if path.contains('?') { '&' } else { '?' };
        let mut url = format!("{}{path}{joint}per_page=100", self.rest);
        let mut rows = Vec::new();
        for _ in 0..PAGES {
            let answer = self.call("GET", url, None)?;
            let body = self.read(path, &answer)?;
            let page = body.get(key).unwrap_or(&body);
            rows.extend(page.as_array().cloned().unwrap_or_default());
            match answer.headers.get("link").and_then(|link| next(link)) {
                // The token goes to this address too, so it must be the same server.
                Some(more) if more.starts_with(&format!("{}/", self.rest)) => {
                    url = more.to_string()
                }
                _ => return Ok((rows, false)),
            }
        }
        Ok((rows, true))
    }

    /// One GraphQL request: the data that came, and the first thing that was refused. GitHub
    /// answers the parts that a token can read beside the refusal of the others.
    pub fn graphql(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<(Value, Option<Refusal>), Refusal> {
        let body = json!({ "query": query, "variables": variables });
        let mut answer = self
            .call("POST", self.graphql.clone(), Some(&body))?
            .json()?;
        let refused = answer.pointer("/errors/0").map(|error| {
            let note = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("GitHub refused the request.")
                .to_string();
            match error.get("type").and_then(Value::as_str) {
                Some("NOT_FOUND") => Refusal::Missing(note),
                Some("RATE_LIMITED") => Refusal::Slow { note, after: None },
                Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => Refusal::Denied(note),
                _ => Refusal::Other(note),
            }
        });
        Ok((answer["data"].take(), refused))
    }

    /// A GraphQL change. A part that is refused fails it.
    pub fn mutate(&self, query: &str, variables: Value) -> Result<Value, Refusal> {
        match self.graphql(query, variables)? {
            (_, Some(refused)) => Err(refused),
            (data, None) => Ok(data),
        }
    }
}

/// The address of the next page, out of a `Link` header.
fn next(link: &str) -> Option<&str> {
    link.split(',')
        .find(|part| part.contains("rel=\"next\""))?
        .split_once('<')?
        .1
        .split_once('>')
        .map(|(url, _)| url)
}

/// The old name can be of another repository later, so nothing follows it by itself. It is not
/// [`Refusal::Missing`]: the items are still there.
fn renamed() -> Refusal {
    Refusal::Other("The repository has a new name. Choose it again in the settings.".into())
}

/// A part that this token cannot read, as `None`. A failure of the connection itself stays one, and
/// so does a repository with a new name.
pub fn soft<T>(result: Result<T, Refusal>) -> Result<Option<T>, Refusal> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(refused) if refused == renamed() => Err(refused),
        Err(
            Refusal::Denied(_) | Refusal::Missing(_) | Refusal::Conflict(_) | Refusal::Other(_),
        ) => Ok(None),
        Err(refused) => Err(refused),
    }
}
