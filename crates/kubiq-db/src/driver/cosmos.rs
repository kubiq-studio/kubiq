//! Azure Cosmos DB for NoSQL over its REST API (`x-ms-version: 2018-12-31`), with blocking `ureq`
//! over rustls. No SDK and no async runtime.
//!
//! The config is [`crate::conn::cosmos`]. Every request carries an `authorization` header:
//!
//! | Auth | Header |
//! |---|---|
//! | `key`, `connection_string` | `type=master&ver=1.0&sig=<HMAC-SHA256 of verb, resource type, resource link and x-ms-date>` |
//! | `entra` | `type=aad&ver=1.0&sig=<token>`, the token from the host's [`TokenSource`] |
//! | `azure_cli` | the same, `az account get-access-token --resource https://cosmos.azure.com`, cached |
//! | `service_principal` | the same, the client-credentials grant at `login.microsoftonline.com` (public cloud), cached |
//!
//! A `401` on a token asks the source once more. A `429` waits `x-ms-retry-after-ms` (5 s at
//! most) and sends once more.
//!
//! Tree: databases (`GET /dbs`) → containers (`GET /dbs/{db}/colls`). The indexes are the
//! container's indexing policy: one [`IndexInfo`] for each included path, excluded path,
//! composite index, spatial index and unique key.
//!
//! Queries: SQL only (`DocCaps::sql`). A page is `POST …/docs` with
//! `x-ms-documentdb-query-enablecrosspartition`, `x-ms-max-item-count` from the page limit and
//! `x-ms-continuation` from the page's continuation. The gateway refuses a cross-partition query
//! with `ORDER BY`, `TOP`, `DISTINCT`, `GROUP BY`, `OFFSET` or an aggregate. Then the driver reads
//! the partition key ranges (`GET …/pkranges`) and runs the query on each range in turn, the
//! range and its own continuation packed in the page's continuation. **The results of the ranges
//! are concatenated, not merged**: `ORDER BY` holds inside each range only, `TOP n` gives up to
//! `n` documents from each range, and an aggregate gives one row for each range. Good enough to
//! browse. The documents keep their system properties (`_rid`, `_self`, `_etag`, `_attachments`,
//! `_ts`).
//!
//! Writes: insert (`POST …/docs`), replace (`PUT …/docs/{id}`), delete (`DELETE …/docs/{id}`),
//! with the partition key header from the edit or read from the document by the container's
//! partition key paths. A read-only config refuses them. `explain` is unsupported.
//!
//! Every request goes to the configured endpoint. The driver never follows the endpoints the
//! account metadata (`GET /`) names: the emulator names `127.0.0.1` or its container's name
//! there, which a client outside the container cannot reach.
//!
//! The emulator (`params["emulator"]`) serves a self-signed certificate. The driver skips the
//! certificate check only where [`cfgx::accepts_any_cert`] says so: an emulator config on a
//! loopback host, or on another host with an explicit trust. An empty key is the emulator's
//! public key ([`cfgx::apply_emulator_preset`]).

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value as Json, json};
use sha2::Sha256;

use super::databricks::{Auth, azure_cli_token, cached, error_message, parse_token_response};
use super::{DocConnection, TokenSource};
use crate::conn::cosmos::{self as cfgx, CosmosAuth};
use crate::conn::{ConnectionConfig, DbKind};
use crate::doc::{
    ApplyReport, CollKind, CollRef, CollectionInfo, Doc, DocCaps, DocEdit, DocPage, DocQuery,
    IndexInfo, Page,
};
use crate::model::{DbError, Result};

/// The REST API version every request names.
const API_VERSION: &str = "2018-12-31";
/// The largest response body read.
const BODY_LIMIT: u64 = 64 * 1024 * 1024;
/// The prefix of a continuation that runs the query range by range.
const RANGES_PREFIX: &str = "kubiq-ranges:";
/// The longest wait a `429` gets.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(5);

/// Open a Cosmos DB connection and check it with one round trip. `token` is the host's Entra
/// token source (`auth = entra`). The driver builds its own for `azure_cli` and
/// `service_principal`.
pub fn connect(
    cfg: &ConnectionConfig,
    token: Option<TokenSource>,
) -> Result<Box<dyn DocConnection>> {
    cfgx::validate(cfg)?;
    let mut cfg = cfg.clone();
    cfgx::apply_emulator_preset(&mut cfg);
    let cfg = &cfg;
    let auth = CosmosAuth::of(cfg);
    let (host, port, key) = if auth == CosmosAuth::ConnectionString {
        let text = cfg.password.as_deref().unwrap_or_default();
        let cs = cfgx::parse_conn_string(text).ok_or_else(|| {
            DbError::Connect("the connection string has no AccountEndpoint or AccountKey".into())
        })?;
        (cs.host, cs.port, Some(cs.key))
    } else {
        let raw = cfg.host.as_deref().unwrap_or_default();
        let (host, port) = cfgx::normalize_endpoint(raw)
            .ok_or_else(|| DbError::Connect(format!("`{raw}` is not an account endpoint")))?;
        let key = (auth == CosmosAuth::Key).then(|| cfg.password.clone().unwrap_or_default());
        (host, cfg.port.filter(|p| *p != 443).or(port), key)
    };
    if key.is_none() && !cfgx::takes_azure_token(&host) {
        return Err(DbError::Connect(format!(
            "{host} is not a Cosmos DB account endpoint: Kubiq sends a Microsoft Entra token only \
             to *.documents.azure.com and the other Azure clouds' endpoints. Use the account key \
             for another host"
        )));
    }
    let base = match port {
        Some(p) => format!("https://{host}:{p}"),
        None => format!("https://{host}"),
    };
    let insecure = cfgx::accepts_any_cert(cfg, &host);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(120)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .disable_verification(insecure)
                .build(),
        )
        .build()
        .into();
    let signer = match (key, token) {
        (Some(key), _) => {
            if key.is_empty() {
                return Err(DbError::Connect("the account key is missing".into()));
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(key.trim())
                .map_err(|_| DbError::Connect("the account key is not base64".into()))?;
            Signer::Key(bytes)
        }
        (None, Some(source)) => Signer::Token(Auth {
            source,
            cache: None,
        }),
        (None, None) => Signer::Token(own_token_source(cfg, auth, &agent)?),
    };
    let mut conn = Cosmos {
        agent,
        base,
        signer,
        read_only: cfg.read_only,
        containers: HashMap::new(),
    };
    conn.ping().map_err(|e| match e {
        DbError::Query(m) | DbError::Disconnected(m) | DbError::NotFound(m) => DbError::Connect(m),
        e => e,
    })?;
    Ok(Box::new(conn))
}

/// The token source of an `azure_cli` or `service_principal` config. `entra` needs the host's.
fn own_token_source(cfg: &ConnectionConfig, auth: CosmosAuth, agent: &ureq::Agent) -> Result<Auth> {
    match auth {
        CosmosAuth::AzureCli => Ok(cached(|| azure_cli_token(cfgx::AZURE_RESOURCE))),
        CosmosAuth::ServicePrincipal => {
            let tenant = cfgx::param(cfg, cfgx::TENANT_ID)
                .unwrap_or_default()
                .to_string();
            let id = cfgx::param(cfg, cfgx::CLIENT_ID)
                .unwrap_or_default()
                .to_string();
            let secret = cfg
                .password
                .clone()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| DbError::Connect("the client secret is missing".into()))?;
            let agent = agent.clone();
            Ok(cached(move || sp_token(&agent, &tenant, &id, &secret)))
        }
        _ => Err(DbError::Connect(
            "a Microsoft Entra connection needs the Kubiq host to sign in".into(),
        )),
    }
}

/// The client-credentials grant of a service principal, for the Cosmos DB resource.
fn sp_token(
    agent: &ureq::Agent,
    tenant: &str,
    id: &str,
    secret: &str,
) -> std::result::Result<(String, Duration), String> {
    let url = format!(
        "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
        encode(tenant)
    );
    let form = format!(
        "grant_type=client_credentials&client_id={}&client_secret={}&scope={}",
        encode(id),
        encode(secret),
        encode(&format!("{}/.default", cfgx::AZURE_RESOURCE))
    );
    let mut resp = agent
        .post(&url)
        .content_type("application/x-www-form-urlencoded")
        .send(form)
        .map_err(|e| format!("token request failed: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("token response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "the identity platform answered {status}: {}",
            error_message(&text)
        ));
    }
    parse_token_response(&text, "access_token", "expires_in")
}

// ---- signing ----------------------------------------------------------------------------------

enum Signer {
    /// The decoded account key.
    Key(Vec<u8>),
    Token(Auth),
}

/// The master-key signature: base64 HMAC-SHA256 of
/// `lower(verb)\nlower(resource type)\nresource link\nlower(date)\n\n`.
fn master_signature(key: &[u8], verb: &str, rtype: &str, link: &str, date: &str) -> String {
    let text = format!(
        "{}\n{}\n{}\n{}\n\n",
        verb.to_lowercase(),
        rtype.to_lowercase(),
        link,
        date.to_lowercase()
    );
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(text.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

/// The `authorization` header of a master-key request, URL-encoded.
fn master_header(key: &[u8], verb: &str, rtype: &str, link: &str, date: &str) -> String {
    let sig = master_signature(key, verb, rtype, link, date);
    encode(&format!("type=master&ver=1.0&sig={sig}"))
}

/// The `authorization` header of an Entra token, URL-encoded.
fn aad_header(token: &str) -> String {
    encode(&format!("type=aad&ver=1.0&sig={token}"))
}

/// `x-ms-date`: RFC 1123 in GMT.
fn rfc1123(at: SystemTime) -> String {
    let secs = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_default()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

/// Percent-encode every byte that is not unreserved (RFC 3986).
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---- HTTP -------------------------------------------------------------------------------------

/// One request: the method, the resource type and link the signature names, the extra headers
/// and the body. The URL path is the link, each segment encoded.
struct Req<'a> {
    method: &'a str,
    rtype: &'a str,
    /// `dbs/{db}/colls/{c}`: the resource, unencoded. The URL is `/{link}` or `/{link}/{rtype}`.
    link: String,
    /// The request addresses the feed of `rtype` under `link` (a list or a create).
    feed: bool,
    headers: Vec<(&'static str, String)>,
    body: Option<String>,
}

impl Req<'_> {
    fn path(&self) -> String {
        let mut path = String::new();
        for seg in self.link.split('/').filter(|s| !s.is_empty()) {
            path.push('/');
            path.push_str(&encode(seg));
        }
        if self.feed && !self.rtype.is_empty() {
            path.push('/');
            path.push_str(self.rtype);
        }
        if path.is_empty() {
            path.push('/');
        }
        path
    }
}

/// What a `2xx` answered.
#[derive(Debug, Default)]
struct Resp {
    body: Json,
    continuation: Option<String>,
    charge: Option<f64>,
}

/// An error status and body as a [`DbError`].
fn status_error(status: u16, text: &str) -> DbError {
    let msg = error_message(text);
    // The gateway's message carries an `ActivityId, …` tail: keep the first line.
    let msg = msg.lines().next().unwrap_or_default().trim().to_string();
    match status {
        401 | 403 => DbError::Connect(format!("access denied ({status}): {msg}")),
        404 => DbError::NotFound(msg),
        _ => DbError::Query(format!("{status}: {msg}")),
    }
}

/// Whether a query error asks for a query plan the gateway cannot serve.
fn needs_ranges(e: &DbError) -> bool {
    matches!(e, DbError::Query(m) if m.starts_with("400")
        && m.to_ascii_lowercase().contains("directly served by the gateway"))
}

struct Cosmos {
    agent: ureq::Agent,
    base: String,
    signer: Signer,
    read_only: bool,
    /// Container definitions read so far, by collection.
    containers: HashMap<CollRef, Json>,
}

impl Cosmos {
    fn send(&self, req: &Req) -> Result<Resp> {
        let (mut retried_auth, mut retried_busy) = (false, false);
        loop {
            let date = rfc1123(SystemTime::now());
            let auth = match &self.signer {
                Signer::Key(key) => master_header(key, req.method, req.rtype, &req.link, &date),
                Signer::Token(a) => aad_header(&(a.source)().map_err(DbError::Connect)?),
            };
            let url = format!("{}{}", self.base, req.path());
            let mut b = ureq::http::Request::builder()
                .method(req.method)
                .uri(&url)
                .header("authorization", &auth)
                .header("x-ms-date", &date)
                .header("x-ms-version", API_VERSION)
                .header("accept", "application/json");
            for (k, v) in &req.headers {
                b = b.header(*k, v);
            }
            if req.body.is_some() && !req.headers.iter().any(|(k, _)| *k == "content-type") {
                b = b.header("content-type", "application/json");
            }
            let sent = match &req.body {
                Some(body) => b
                    .body(body.clone())
                    .map_err(|e| DbError::Query(e.to_string()))
                    .and_then(|r| {
                        self.agent
                            .run(r)
                            .map_err(|e| DbError::Disconnected(format!("{}: {e}", self.base)))
                    }),
                None => b
                    .body(())
                    .map_err(|e| DbError::Query(e.to_string()))
                    .and_then(|r| {
                        self.agent
                            .run(r)
                            .map_err(|e| DbError::Disconnected(format!("{}: {e}", self.base)))
                    }),
            };
            let mut resp = sent?;
            let status = resp.status().as_u16();
            let header = |name: &str| {
                resp.headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string)
            };
            let continuation = header("x-ms-continuation").filter(|c| !c.is_empty());
            let charge = header("x-ms-request-charge").and_then(|c| c.parse().ok());
            let wait = header("x-ms-retry-after-ms").and_then(|w| w.parse::<u64>().ok());
            let text = resp
                .body_mut()
                .with_config()
                .limit(BODY_LIMIT)
                .read_to_string()
                .map_err(|e| DbError::Disconnected(e.to_string()))?;
            if status == 401
                && !retried_auth
                && let Signer::Token(a) = &self.signer
            {
                retried_auth = true;
                if let Some(cache) = &a.cache {
                    cache.clear();
                }
                continue;
            }
            if status == 429 && !retried_busy {
                retried_busy = true;
                let wait = Duration::from_millis(wait.unwrap_or(1000)).min(MAX_RETRY_WAIT);
                std::thread::sleep(wait);
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(status_error(status, &text));
            }
            let body = if text.trim().is_empty() {
                Json::Null
            } else {
                serde_json::from_str(&text)
                    .map_err(|e| DbError::Query(format!("unreadable answer: {e}")))?
            };
            return Ok(Resp {
                body,
                continuation,
                charge,
            });
        }
    }

    /// Every item of a feed (`GET …/{rtype}`), following continuations. `field` names the array
    /// in the answer (`Databases`, `DocumentCollections`, `PartitionKeyRanges`).
    fn feed(&self, rtype: &str, link: String, field: &str) -> Result<Vec<Json>> {
        let mut out = Vec::new();
        let mut cont: Option<String> = None;
        for _ in 0..100 {
            let mut headers = Vec::new();
            if let Some(c) = &cont {
                headers.push(("x-ms-continuation", c.clone()));
            }
            let resp = self.send(&Req {
                method: "GET",
                rtype,
                link: link.clone(),
                feed: true,
                headers,
                body: None,
            })?;
            if let Some(items) = resp.body.get(field).and_then(Json::as_array) {
                out.extend(items.iter().cloned());
            }
            cont = resp.continuation;
            if cont.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// The container's definition, read once.
    fn container(&mut self, coll: &CollRef) -> Result<&Json> {
        if !self.containers.contains_key(coll) {
            let resp = self.send(&Req {
                method: "GET",
                rtype: "colls",
                link: coll_link(coll),
                feed: false,
                headers: Vec::new(),
                body: None,
            })?;
            self.containers.insert(coll.clone(), resp.body);
        }
        Ok(&self.containers[coll])
    }

    /// The partition key ranges of a container, in key order.
    fn ranges(&self, coll: &CollRef) -> Result<Vec<String>> {
        let mut ranges = self.feed("pkranges", coll_link(coll), "PartitionKeyRanges")?;
        ranges.sort_by(|a, b| {
            let min = |r: &Json| r["minInclusive"].as_str().unwrap_or_default().to_string();
            min(a).cmp(&min(b))
        });
        Ok(ranges
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_string))
            .collect())
    }

    /// One query page, on one partition key range when `range` is set.
    fn query_page(
        &self,
        coll: &CollRef,
        body: &str,
        limit: u32,
        continuation: Option<&str>,
        range: Option<&str>,
    ) -> Result<Resp> {
        let mut headers = vec![
            ("content-type", "application/query+json".to_string()),
            ("x-ms-documentdb-isquery", "True".to_string()),
            (
                "x-ms-documentdb-query-enablecrosspartition",
                "True".to_string(),
            ),
            ("x-ms-max-item-count", limit.max(1).to_string()),
        ];
        if let Some(c) = continuation {
            headers.push(("x-ms-continuation", c.to_string()));
        }
        if let Some(r) = range {
            headers.push(("x-ms-documentdb-partitionkeyrangeid", r.to_string()));
        }
        self.send(&Req {
            method: "POST",
            rtype: "docs",
            link: coll_link(coll),
            feed: true,
            headers,
            body: Some(body.to_string()),
        })
    }

    /// One page range by range: `state` is the range index and its own continuation.
    fn query_ranges(
        &self,
        coll: &CollRef,
        body: &str,
        limit: u32,
        state: RangeState,
    ) -> Result<(Resp, Option<String>)> {
        let ranges = self.ranges(coll)?;
        let Some(range) = ranges.get(state.i) else {
            return Ok((Resp::default(), None));
        };
        let resp = self.query_page(coll, body, limit, state.c.as_deref(), Some(range))?;
        let next = match &resp.continuation {
            Some(c) => Some(RangeState {
                i: state.i,
                c: Some(c.clone()),
            }),
            None if state.i + 1 < ranges.len() => Some(RangeState {
                i: state.i + 1,
                c: None,
            }),
            None => None,
        };
        Ok((resp, next.map(|s| s.encode())))
    }

    fn run_sql(&self, coll: &CollRef, body: &str, page: &Page) -> Result<DocPage> {
        let start = Instant::now();
        let (resp, next) = match page.continuation.as_deref().and_then(RangeState::decode) {
            Some(state) => self.query_ranges(coll, body, page.limit, state)?,
            None => {
                match self.query_page(coll, body, page.limit, page.continuation.as_deref(), None) {
                    Ok(resp) => {
                        let next = resp.continuation.clone();
                        (resp, next)
                    }
                    Err(e) if needs_ranges(&e) && page.continuation.is_none() => {
                        self.query_ranges(coll, body, page.limit, RangeState { i: 0, c: None })?
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        Ok(doc_page(resp, next, start.elapsed().as_millis() as u64))
    }

    fn write(&self, coll: &CollRef, edit: &DocEdit, pk: Option<Json>) -> Result<()> {
        let mut headers = Vec::new();
        if let Some(pk) = pk {
            headers.push(("x-ms-documentdb-partitionkey", pk.to_string()));
        }
        let req = match edit {
            DocEdit::Insert { doc } => Req {
                method: "POST",
                rtype: "docs",
                link: coll_link(coll),
                feed: true,
                headers,
                body: Some(doc.to_string()),
            },
            DocEdit::Replace { id, doc, .. } => Req {
                method: "PUT",
                rtype: "docs",
                link: format!("{}/docs/{}", coll_link(coll), doc_id(id)?),
                feed: false,
                headers,
                body: Some(doc.to_string()),
            },
            DocEdit::Delete { id, .. } => Req {
                method: "DELETE",
                rtype: "docs",
                link: format!("{}/docs/{}", coll_link(coll), doc_id(id)?),
                feed: false,
                headers,
                body: None,
            },
        };
        self.send(&req).map(|_| ())
    }
}

/// Where a range-by-range query stands, packed in a page's continuation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RangeState {
    i: usize,
    c: Option<String>,
}

impl RangeState {
    fn encode(&self) -> String {
        format!("{RANGES_PREFIX}{}", json!({"i": self.i, "c": self.c}))
    }

    fn decode(s: &str) -> Option<RangeState> {
        let v: Json = serde_json::from_str(s.strip_prefix(RANGES_PREFIX)?).ok()?;
        Some(RangeState {
            i: usize::try_from(v["i"].as_u64()?).ok()?,
            c: v["c"].as_str().map(str::to_string),
        })
    }
}

fn coll_link(coll: &CollRef) -> String {
    format!("dbs/{}/colls/{}", coll.database, coll.collection)
}

/// A document id: Cosmos DB ids are strings.
fn doc_id(id: &Doc) -> Result<String> {
    match id {
        Doc::String(s) if !s.is_empty() => Ok(s.clone()),
        Doc::Number(n) => Ok(n.to_string()),
        _ => Err(DbError::Query(format!("`{id}` is not a document id"))),
    }
}

/// The query body: `{"query": …, "parameters": [{"name": "@p", "value": …}]}`.
fn query_body(query: &DocQuery) -> Result<String> {
    let DocQuery::Sql { text, params } = query else {
        return Err(DbError::Unsupported(
            "Cosmos DB for NoSQL runs SQL queries only".into(),
        ));
    };
    let parameters: Vec<Json> = params
        .iter()
        .map(|(name, value)| {
            let name = if name.starts_with('@') {
                name.clone()
            } else {
                format!("@{name}")
            };
            json!({"name": name, "value": value})
        })
        .collect();
    Ok(json!({"query": text, "parameters": parameters}).to_string())
}

/// A query answer and the next continuation as a page.
fn doc_page(resp: Resp, next: Option<String>, elapsed_ms: u64) -> DocPage {
    let docs = resp
        .body
        .get("Documents")
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    DocPage {
        docs,
        has_more: next.is_some(),
        continuation: next,
        charge: resp.charge,
        elapsed_ms,
    }
}

/// The partition key paths of a container definition (`partitionKey.paths`). Empty for a
/// container without a partition key.
fn partition_paths(container: &Json) -> Vec<String> {
    container["partitionKey"]["paths"]
        .as_array()
        .map(|p| {
            p.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The value at a partition key path (`/a/b`, `/"a b"`) in a document. `None` when absent.
fn value_at<'a>(doc: &'a Doc, path: &str) -> Option<&'a Doc> {
    let mut at = doc;
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        let seg = seg
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(seg);
        at = at.get(seg)?;
    }
    Some(at)
}

/// The partition key header value (`["v"]`, `["a", 1]` for a hierarchical key) for a document.
/// An absent value is `{}`, the undefined partition key.
fn partition_from_doc(paths: &[String], doc: &Doc) -> Json {
    Json::Array(
        paths
            .iter()
            .map(|p| value_at(doc, p).cloned().unwrap_or_else(|| json!({})))
            .collect(),
    )
}

/// The partition key header an edit's own `partition` gives: an array is the full key, any
/// other value is a one-path key.
fn partition_from_edit(v: &Doc) -> Json {
    match v {
        Json::Array(_) => v.clone(),
        _ => Json::Array(vec![v.clone()]),
    }
}

/// The index entries of a container's indexing and unique key policies.
fn index_entries(container: &Json) -> Vec<IndexInfo> {
    let policy = &container["indexingPolicy"];
    let mut out = Vec::new();
    let paths = |key: &str| policy[key].as_array().cloned().unwrap_or_default();
    for p in paths("includedPaths") {
        let name = format!("included {}", p["path"].as_str().unwrap_or("?"));
        out.push(IndexInfo {
            name,
            keys: p,
            unique: false,
        });
    }
    for p in paths("excludedPaths") {
        let name = format!("excluded {}", p["path"].as_str().unwrap_or("?"));
        out.push(IndexInfo {
            name,
            keys: p,
            unique: false,
        });
    }
    for c in paths("compositeIndexes") {
        let parts: Vec<String> = c
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|p| {
                        format!(
                            "{} {}",
                            p["path"].as_str().unwrap_or("?"),
                            p["order"].as_str().unwrap_or("ascending")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(IndexInfo {
            name: format!("composite {}", parts.join(", ")),
            keys: c,
            unique: false,
        });
    }
    for s in paths("spatialIndexes") {
        let name = format!("spatial {}", s["path"].as_str().unwrap_or("?"));
        out.push(IndexInfo {
            name,
            keys: s,
            unique: false,
        });
    }
    for u in container["uniqueKeyPolicy"]["uniqueKeys"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let parts: Vec<&str> = u["paths"]
            .as_array()
            .map(|a| a.iter().filter_map(Json::as_str).collect())
            .unwrap_or_default();
        out.push(IndexInfo {
            name: format!("unique {}", parts.join(", ")),
            keys: u.clone(),
            unique: true,
        });
    }
    out
}

impl DocConnection for Cosmos {
    fn kind(&self) -> DbKind {
        DbKind::Cosmos
    }

    fn caps(&self) -> DocCaps {
        DocCaps::of(DbKind::Cosmos).unwrap_or_default()
    }

    fn ping(&mut self) -> Result<()> {
        self.send(&Req {
            method: "GET",
            rtype: "",
            link: String::new(),
            feed: false,
            headers: Vec::new(),
            body: None,
        })
        .map(|_| ())
    }

    fn databases(&mut self) -> Result<Vec<String>> {
        let mut names: Vec<String> = self
            .feed("dbs", String::new(), "Databases")?
            .iter()
            .filter_map(|d| d["id"].as_str().map(str::to_string))
            .collect();
        names.sort();
        Ok(names)
    }

    fn collections(&mut self, database: &str) -> Result<Vec<CollectionInfo>> {
        let items = self.feed("colls", format!("dbs/{database}"), "DocumentCollections")?;
        let mut out: Vec<CollectionInfo> = Vec::new();
        for c in items {
            let Some(name) = c["id"].as_str().map(str::to_string) else {
                continue;
            };
            out.push(CollectionInfo {
                name: name.clone(),
                kind: CollKind::Container,
                count: None,
                partition_key: partition_paths(&c).first().cloned(),
            });
            self.containers.insert(CollRef::new(database, name), c);
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn indexes(&mut self, coll: &CollRef) -> Result<Vec<IndexInfo>> {
        // Read fresh: the policy can change while the session lasts.
        self.containers.remove(coll);
        Ok(index_entries(self.container(coll)?))
    }

    fn query(&mut self, coll: &CollRef, query: &DocQuery, page: &Page) -> Result<DocPage> {
        let body = query_body(query)?;
        self.run_sql(coll, &body, page)
    }

    fn sample(&mut self, coll: &CollRef, n: u32) -> Result<Vec<Doc>> {
        let n = n.max(1);
        let body = query_body(&DocQuery::Sql {
            text: format!("SELECT TOP {n} * FROM c"),
            params: Default::default(),
        })?;
        let mut docs = Vec::new();
        let mut page = Page {
            skip: 0,
            limit: n,
            continuation: None,
        };
        for _ in 0..50 {
            let got = self.run_sql(coll, &body, &page)?;
            docs.extend(got.docs);
            if docs.len() >= n as usize || !got.has_more {
                break;
            }
            page.continuation = got.continuation;
        }
        docs.truncate(n as usize);
        Ok(docs)
    }

    fn apply(&mut self, coll: &CollRef, edits: &[DocEdit]) -> Result<ApplyReport> {
        if self.read_only {
            return Err(DbError::ReadOnly("the connection is read-only".into()));
        }
        let paths = partition_paths(self.container(coll)?);
        let mut report = ApplyReport::default();
        for edit in edits {
            let pk = if paths.is_empty() {
                None
            } else {
                match edit {
                    DocEdit::Insert { doc } => Some(partition_from_doc(&paths, doc)),
                    DocEdit::Replace { partition, doc, .. } => Some(
                        partition
                            .as_ref()
                            .map(partition_from_edit)
                            .unwrap_or_else(|| partition_from_doc(&paths, doc)),
                    ),
                    DocEdit::Delete { partition, .. } => {
                        Some(partition.as_ref().map(partition_from_edit).ok_or_else(|| {
                            DbError::Query("the partition key value is missing".into())
                        })?)
                    }
                }
            };
            self.write(coll, edit, pk)?;
            match edit {
                DocEdit::Insert { .. } => report.inserted += 1,
                DocEdit::Replace { .. } => report.replaced += 1,
                DocEdit::Delete { .. } => report.deleted += 1,
            }
        }
        Ok(report)
    }

    fn explain(&mut self, _coll: &CollRef, _query: &DocQuery) -> Result<Doc> {
        Err(DbError::Unsupported(
            "Cosmos DB gives no query plan here".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use super::*;

    #[test]
    fn an_entra_token_goes_only_to_a_cosmos_endpoint() {
        assert!(cfgx::takes_azure_token("acct.documents.azure.com"));
        assert!(cfgx::takes_azure_token("acct.documents.azure.cn"));
        assert!(!cfgx::takes_azure_token(
            "acct.documents.azure.com.evil.example"
        ));
        assert!(!cfgx::takes_azure_token("localhost"));
        let never: TokenSource = Arc::new(|| panic!("a refused host must never get a token"));
        for auth in ["entra", "azure_cli", "service_principal"] {
            let mut cfg = ConnectionConfig::new(DbKind::Cosmos);
            cfg.host = Some("evil.example".into());
            cfg.password = Some("secret".into());
            for (k, v) in [
                (cfgx::AUTH, auth),
                (cfgx::CONNECTION, "01J0000000000000000000000"),
                (cfgx::TENANT_ID, "t"),
                (cfgx::CLIENT_ID, "c"),
            ] {
                cfg.params.insert(k.into(), v.into());
            }
            let token = (auth == "entra").then(|| never.clone());
            let error = connect(&cfg, token).err().expect("refused");
            assert!(
                error
                    .to_string()
                    .contains("not a Cosmos DB account endpoint"),
                "{auth}: {error}"
            );
        }
    }

    #[test]
    fn the_master_signature_matches_the_documented_example() {
        let key = base64::engine::general_purpose::STANDARD
            .decode(
                "dsZQi3KtZmCv1ljt3VNWNm7sQUF1y5rJfC6kv5JiwvW0EndXdDku/dkKBp8/ufDToSxLzR4y+O/0H/t4bQtVNw==",
            )
            .unwrap();
        let date = "Thu, 27 Apr 2017 00:51:12 GMT";
        assert_eq!(
            master_signature(&key, "GET", "dbs", "dbs/ToDoList", date),
            "c09PEVJrgp2uQRkr934kFbTqhByc7TVr3OHyqlu+c+c="
        );
        assert_eq!(
            master_header(&key, "GET", "dbs", "dbs/ToDoList", date),
            "type%3Dmaster%26ver%3D1.0%26sig%3Dc09PEVJrgp2uQRkr934kFbTqhByc7TVr3OHyqlu%2Bc%2Bc%3D"
        );
    }

    #[test]
    fn the_aad_header_and_the_date() {
        assert_eq!(
            aad_header("ey.J-x"),
            "type%3Daad%26ver%3D1.0%26sig%3Dey.J-x"
        );
        let at = UNIX_EPOCH + Duration::from_secs(1_493_254_272);
        assert_eq!(rfc1123(at), "Thu, 27 Apr 2017 00:51:12 GMT");
    }

    #[test]
    fn request_paths_encode_each_segment() {
        let req = |link: &str, rtype, feed| Req {
            method: "GET",
            rtype,
            link: link.into(),
            feed,
            headers: Vec::new(),
            body: None,
        };
        assert_eq!(req("", "", false).path(), "/");
        assert_eq!(req("", "dbs", true).path(), "/dbs");
        assert_eq!(req("dbs/my db", "colls", true).path(), "/dbs/my%20db/colls");
        assert_eq!(
            req("dbs/d/colls/c/docs/a+b", "docs", false).path(),
            "/dbs/d/colls/c/docs/a%2Bb"
        );
    }

    #[test]
    fn partition_keys_come_from_the_document_by_path() {
        let doc = json!({"id": "1", "tenant": "t1", "a": {"b": 7}, "x y": true});
        assert_eq!(value_at(&doc, "/a/b"), Some(&json!(7)));
        assert_eq!(value_at(&doc, "/\"x y\""), Some(&json!(true)));
        assert_eq!(value_at(&doc, "/a/c"), None);
        let paths = vec!["/tenant".to_string(), "/a/b".to_string()];
        assert_eq!(partition_from_doc(&paths, &doc), json!(["t1", 7]));
        assert_eq!(
            partition_from_doc(&["/missing".to_string()], &doc),
            json!([{}])
        );
        assert_eq!(partition_from_edit(&json!("t1")), json!(["t1"]));
        assert_eq!(partition_from_edit(&json!(["t1", 7])), json!(["t1", 7]));
        let container = json!({"partitionKey": {"paths": ["/tenant"], "kind": "Hash"}});
        assert_eq!(partition_paths(&container), ["/tenant"]);
    }

    #[test]
    fn the_query_body_names_its_parameters() {
        let mut params = BTreeMap::new();
        params.insert("status".to_string(), json!("open"));
        params.insert("@n".to_string(), json!(3));
        let body = query_body(&DocQuery::Sql {
            text: "SELECT * FROM c WHERE c.status = @status".into(),
            params,
        })
        .unwrap();
        let v: Json = serde_json::from_str(&body).unwrap();
        assert_eq!(v["query"], "SELECT * FROM c WHERE c.status = @status");
        assert_eq!(
            v["parameters"],
            json!([{"name": "@n", "value": 3}, {"name": "@status", "value": "open"}])
        );
        let find = DocQuery::Find {
            filter: json!({}),
            projection: None,
            sort: None,
        };
        assert!(matches!(query_body(&find), Err(DbError::Unsupported(_))));
    }

    #[test]
    fn a_query_answer_maps_to_a_page() {
        let resp = Resp {
            body: json!({"_rid": "x", "Documents": [{"id": "1", "_ts": 5}, {"id": "2"}], "_count": 2}),
            continuation: Some("{\"token\":\"+RID:abc\"}".into()),
            charge: Some(2.83),
        };
        let next = resp.continuation.clone();
        let page = doc_page(resp, next, 12);
        assert_eq!(page.docs.len(), 2);
        assert_eq!(page.docs[0]["_ts"], 5);
        assert!(page.has_more);
        assert_eq!(
            page.continuation.as_deref(),
            Some("{\"token\":\"+RID:abc\"}")
        );
        assert_eq!(page.charge, Some(2.83));
        let last = doc_page(
            Resp {
                body: json!({"Documents": []}),
                ..Resp::default()
            },
            None,
            1,
        );
        assert!(!last.has_more);
    }

    #[test]
    fn range_state_round_trips_and_errors_map() {
        let s = RangeState {
            i: 2,
            c: Some("{\"t\":1}".into()),
        };
        assert_eq!(RangeState::decode(&s.encode()), Some(s));
        assert_eq!(RangeState::decode("{\"token\":1}"), None);
        let e = status_error(
            400,
            r#"{"code":"BadRequest","message":"The provided cross partition query can not be directly served by the gateway.\r\nActivityId: 1"}"#,
        );
        assert!(needs_ranges(&e));
        assert!(matches!(status_error(403, "{}"), DbError::Connect(_)));
        assert_eq!(
            status_error(404, r#"{"code":"NotFound","message":"Resource Not Found"}"#),
            DbError::NotFound("Resource Not Found".into())
        );
    }

    #[test]
    fn indexes_come_from_the_policies() {
        let c = json!({
            "indexingPolicy": {
                "includedPaths": [{"path": "/*"}],
                "excludedPaths": [{"path": "/\"_etag\"/?"}],
                "compositeIndexes": [[{"path": "/a", "order": "ascending"}, {"path": "/b", "order": "descending"}]]
            },
            "uniqueKeyPolicy": {"uniqueKeys": [{"paths": ["/email"]}]}
        });
        let names: Vec<String> = index_entries(&c).into_iter().map(|i| i.name).collect();
        assert_eq!(
            names,
            [
                "included /*",
                "excluded /\"_etag\"/?",
                "composite /a ascending, /b descending",
                "unique /email"
            ]
        );
        assert!(index_entries(&c)[3].unique);
    }
}
