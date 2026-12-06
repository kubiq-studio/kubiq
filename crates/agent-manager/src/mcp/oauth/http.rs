//! The HTTP requests of the OAuth flow. Redirects are off and every request has a timeout.

use std::time::Duration;

use anyhow::{Context, anyhow};
use serde_json::Value;

use crate::Result;

/// The time limit of one metadata or registration request.
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
/// The time limit of one token request.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(30);

/// A response, read whole: its status, the headers the flow reads, and its body.
pub(super) struct Reply {
    pub status: u16,
    pub www_authenticate: Option<String>,
    pub body: String,
}

impl Reply {
    /// The body as JSON, or `None` when it is not JSON.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.body).ok()
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    // Proxies come from the environment by default in ureq 3. A redirect is never followed: an
    // OAuth endpoint that redirects is an error, and following one could send a token elsewhere.
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}

fn read(mut response: ureq::http::Response<ureq::Body>) -> Result<Reply> {
    let status = response.status().as_u16();
    let www_authenticate = response
        .headers()
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = response
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_string()
        .unwrap_or_default();
    Ok(Reply {
        status,
        www_authenticate,
        body,
    })
}

/// GET `url` and read a JSON object. `Ok(None)` when the server answers with an error status or
/// with something that is not a JSON object.
pub(super) fn get_json(url: &str) -> Result<Option<Value>> {
    let reply = agent(METADATA_TIMEOUT)
        .get(url)
        .header("Accept", "application/json")
        .header("MCP-Protocol-Version", "2025-11-25")
        .call()
        .map_err(|e| anyhow!("GET {url}: {e}"))
        .and_then(read)?;
    if !reply.ok() {
        return Ok(None);
    }
    Ok(reply.json().filter(Value::is_object))
}

/// The unauthenticated probe of an MCP server: an `initialize` request with no token.
pub(super) fn probe(url: &str) -> Result<Reply> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "agent-manager", "version": env!("CARGO_PKG_VERSION")},
        },
    });
    agent(METADATA_TIMEOUT)
        .post(url)
        .header("Accept", "application/json, text/event-stream")
        .send_json(&body)
        .map_err(|e| anyhow!("POST {url}: {e}"))
        .and_then(read)
}

/// POST a JSON body (dynamic client registration).
pub(super) fn post_json(url: &str, body: &Value) -> Result<Reply> {
    agent(METADATA_TIMEOUT)
        .post(url)
        .header("Accept", "application/json")
        .send_json(body)
        .map_err(|e| anyhow!("POST {url}: {e}"))
        .and_then(read)
}

/// POST a form to a token endpoint, with an optional `Authorization` header.
pub(super) fn post_form(
    url: &str,
    authorization: Option<&str>,
    form: &[(&str, &str)],
) -> Result<Reply> {
    let mut request = agent(TOKEN_TIMEOUT)
        .post(url)
        .header("Accept", "application/json");
    if let Some(value) = authorization {
        request = request.header("Authorization", value);
    }
    request
        .send_form(form.iter().copied())
        .map_err(|e| anyhow!("POST {url}: {e}"))
        .and_then(read)
        .context("the token request failed")
}
