//! Databricks SQL through the SQL Statement Execution REST API (`/api/2.0/sql/statements`) on a SQL
//! warehouse, with blocking `ureq` over rustls. No async runtime and no JDBC/ODBC driver.
//!
//! The config is [`crate::conn::databricks`]: the workspace host, the warehouse HTTP path, the
//! default catalog and the auth kind. Every request carries a bearer token from a
//! [`TokenSource`], asked before each request and once more after a `401`:
//!
//! | Auth | Token |
//! |---|---|
//! | `pat` | the config's password |
//! | `m2m` | `POST https://<host>/oidc/v1/token`, `grant_type=client_credentials`, `scope=all-apis`, the client id and secret as basic auth. Cached until 2 minutes before expiry |
//! | `azure_cli` | `az account get-access-token --resource 2ff814a6-…`. Cached the same way |
//! | `entra` | the host's [`TokenSource`], through [`super::connect_with_token`]. [`super::connect`] refuses it |
//!
//! A statement is `POST /api/2.0/sql/statements` (`wait_timeout` `30s`, `on_wait_timeout`
//! `CONTINUE`, `INLINE` `JSON_ARRAY`), then `GET /api/2.0/sql/statements/{id}` until a terminal
//! state, then every further chunk by its `next_chunk_internal_link`. A row limit asks the API
//! for one row more, and that row sets `truncated`.
//!
//! Tree: catalogs (`SHOW CATALOGS`) → schemas (`SHOW SCHEMAS IN`, `information_schema` left out)
//! → tables and views (`<catalog>.information_schema.tables`). Columns come from
//! `<catalog>.information_schema.columns`, and the informational primary key from
//! `key_column_usage`. [`Connection::use_database`] changes the catalog sent with each statement.
//!
//! Read-only: there is **no server read-only transaction**. The guard is the parser alone: a
//! read-only call runs [`crate::sql::check_read_only`] with the Databricks dialect and refuses
//! anything it does not allow ([`DbError::ReadOnly`]). Cancel is
//! `POST /api/2.0/sql/statements/{id}/cancel`. A timeout is a client-side deadline in the poll
//! loop that cancels the same way. `approx_rows` is always `None`. `EXPLAIN` gives the text plan;
//! `analyze` is unsupported.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::{Value as Json, json};

use super::{
    CancelHandle, ColumnMeta, Connection, DbError, DbObject, ExecOptions, ExecOutcome, ObjectKind,
    Plan, PlanFormat, Result, ResultSet, Structure, StructureScope, TablePart, TableRef, canonical,
    database_or_current, log_statement, loggable, parts, strip_terminator, structure,
};
use crate::conn::databricks::{self as cfgx, DatabricksAuth};
use crate::conn::{ConnectionConfig, DbKind};
use crate::edit::quote_ident;
use crate::plan::PlanNode;
use crate::sql::{Dialect, check_read_only};
use crate::value::Value;

/// Gives a bearer token for the workspace. Called before each request, and once more after a
/// `401`. The error is the message the user sees.
pub type TokenSource = Arc<dyn Fn() -> std::result::Result<String, String> + Send + Sync>;

/// The largest response body read: an `INLINE` chunk is at most 25 MiB.
const BODY_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) fn open(
    cfg: &ConnectionConfig,
    token: Option<TokenSource>,
) -> Result<Box<dyn Connection>> {
    let http_path = cfgx::http_path(cfg).unwrap_or_default();
    let warehouse = cfgx::warehouse_id(http_path)
        .ok_or_else(|| DbError::Connect(format!("no warehouse id in `{http_path}`")))?
        .to_string();
    let host = cfg.effective_host().trim().to_string();
    if (token.is_some() || DatabricksAuth::of(cfg).is_azure_token())
        && !cfgx::takes_azure_token(&host)
    {
        return Err(DbError::Connect(format!(
            "{host} is not an Azure Databricks workspace: Kubiq sends a Microsoft Entra token \
             only to *.azuredatabricks.net and the other Azure clouds' workspaces. Use a personal \
             access token or OAuth M2M for another host"
        )));
    }
    let base = match cfg.effective_port() {
        Some(443) | None => format!("https://{host}"),
        Some(port) => format!("https://{host}:{port}"),
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into();
    let auth = match token {
        Some(source) => Auth {
            source,
            cache: None,
        },
        None => own_token_source(cfg, &agent, &base)?,
    };
    let http = Arc::new(Http { agent, base, auth });
    let cancel = Arc::new(Cancel {
        http: http.clone(),
        running: Mutex::new(None),
        requested: AtomicBool::new(false),
    });
    let home = cfg.database.clone().filter(|d| !d.is_empty());
    let mut conn = Databricks {
        http,
        warehouse,
        catalog: home.clone(),
        home,
        schema: cfgx::default_schema(cfg).map(str::to_string),
        read_only: cfg.read_only,
        cancel,
    };
    // The first statement checks the host, the token, the warehouse and the catalog, and names
    // the catalog the warehouse picked when the config named none.
    let rs = conn
        .catalog_query("SELECT current_catalog()")
        .map_err(|e| match e {
            DbError::Query(m) | DbError::Disconnected(m) => DbError::Connect(m),
            e => e,
        })?;
    if conn.home.is_none() {
        conn.home = rs.rows.first().and_then(|r| match r.first() {
            Some(Value::Text(t)) => Some(t.clone()),
            _ => None,
        });
        conn.catalog = conn.home.clone();
    }
    Ok(Box::new(conn))
}

// ---- tokens -----------------------------------------------------------------------------------

/// A token source and, for the sources the driver builds itself, the cache a `401` clears.
pub(crate) struct Auth {
    pub(crate) source: TokenSource,
    pub(crate) cache: Option<Arc<TokenCache>>,
}

/// A token with its expiry, refreshed by `fetch` 2 minutes before it ends.
pub(crate) struct TokenCache {
    held: Mutex<Option<(String, Instant)>>,
    fetch: Box<dyn Fn() -> std::result::Result<(String, Duration), String> + Send + Sync>,
}

impl TokenCache {
    fn get(&self) -> std::result::Result<String, String> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, until)) = held.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        let (token, life) = (self.fetch)()?;
        let margin = Duration::from_secs(120);
        let until = Instant::now() + life.saturating_sub(margin).max(Duration::from_secs(10));
        *held = Some((token.clone(), until));
        Ok(token)
    }

    pub(crate) fn clear(&self) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

pub(crate) fn cached(
    fetch: impl Fn() -> std::result::Result<(String, Duration), String> + Send + Sync + 'static,
) -> Auth {
    let cache = Arc::new(TokenCache {
        held: Mutex::new(None),
        fetch: Box::new(fetch),
    });
    let c = cache.clone();
    Auth {
        source: Arc::new(move || c.get()),
        cache: Some(cache),
    }
}

/// The token source of a `pat`, `m2m` or `azure_cli` config. `entra` needs the host's.
fn own_token_source(cfg: &ConnectionConfig, agent: &ureq::Agent, base: &str) -> Result<Auth> {
    match DatabricksAuth::of(cfg) {
        DatabricksAuth::Pat => {
            let token = cfg
                .password
                .clone()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| DbError::Connect("the personal access token is missing".into()))?;
            Ok(Auth {
                source: Arc::new(move || Ok(token.clone())),
                cache: None,
            })
        }
        DatabricksAuth::M2m => {
            let id = cfg.user.clone().unwrap_or_default();
            let secret = cfg
                .password
                .clone()
                .filter(|p| !p.is_empty())
                .ok_or_else(|| DbError::Connect("the client secret is missing".into()))?;
            let (agent, url) = (agent.clone(), format!("{base}/oidc/v1/token"));
            Ok(cached(move || m2m_token(&agent, &url, &id, &secret)))
        }
        DatabricksAuth::AzureCli => Ok(cached(|| azure_cli_token(cfgx::AZURE_RESOURCE))),
        DatabricksAuth::Entra => Err(DbError::Connect(
            "a Microsoft Entra connection needs the Kubiq host to sign in".into(),
        )),
    }
}

/// Databricks OAuth M2M: the client-credentials grant at the workspace's token endpoint.
fn m2m_token(
    agent: &ureq::Agent,
    url: &str,
    id: &str,
    secret: &str,
) -> std::result::Result<(String, Duration), String> {
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{id}:{secret}"));
    let mut resp = agent
        .post(url)
        .header("Authorization", format!("Basic {basic}"))
        .content_type("application/x-www-form-urlencoded")
        .send("grant_type=client_credentials&scope=all-apis")
        .map_err(|e| format!("token request failed: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("token response: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "the token endpoint answered {status}: {}",
            error_message(&text)
        ));
    }
    parse_token_response(&text, "access_token", "expires_in")
}

/// The Azure CLI's token for an Azure `resource` (Azure Databricks here, Cosmos DB in
/// `driver::cosmos`).
pub(crate) fn azure_cli_token(resource: &str) -> std::result::Result<(String, Duration), String> {
    let args = [
        "account",
        "get-access-token",
        "--resource",
        resource,
        "--output",
        "json",
    ];
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("az").args(args);
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = std::process::Command::new("az");
        c.args(args);
        c
    };
    let out = cmd
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run the Azure CLI (`az`): {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("the Azure CLI failed: {}", err.trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Json = serde_json::from_str(&text).map_err(|e| format!("the Azure CLI answer: {e}"))?;
    let token = v["accessToken"]
        .as_str()
        .ok_or("the Azure CLI answer has no accessToken")?
        .to_string();
    // `expires_on` (epoch seconds) is in CLI 2.54 and later; older answers get 5 minutes.
    let life = v["expires_on"]
        .as_u64()
        .or_else(|| v["expires_on"].as_str().and_then(|s| s.parse().ok()))
        .and_then(|at| {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some(Duration::from_secs(at.saturating_sub(now)))
        })
        .unwrap_or(Duration::from_secs(300));
    Ok((token, life))
}

/// `{token_key: "…", life_key: seconds}` → (token, life).
pub(crate) fn parse_token_response(
    text: &str,
    token_key: &str,
    life_key: &str,
) -> std::result::Result<(String, Duration), String> {
    let v: Json = serde_json::from_str(text).map_err(|e| format!("token response: {e}"))?;
    let token = v[token_key]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| format!("the token response has no `{token_key}`"))?
        .to_string();
    let life = v[life_key].as_u64().unwrap_or(3600);
    Ok((token, Duration::from_secs(life)))
}

// ---- HTTP -------------------------------------------------------------------------------------

/// The agent, the workspace URL and the token: what the connection and its cancel handle share.
struct Http {
    agent: ureq::Agent,
    base: String,
    auth: Auth,
}

impl Http {
    /// One request with a bearer token; after a `401` the token is asked for again and the
    /// request is sent once more. Answers the parsed body of a `2xx`.
    fn call(&self, method: &str, path: &str, body: Option<&Json>) -> Result<Json> {
        let mut retried = false;
        loop {
            let token = (self.auth.source)().map_err(DbError::Connect)?;
            let url = format!("{}{path}", self.base);
            let auth = format!("Bearer {token}");
            let sent = match (method, body) {
                ("GET", _) => self.agent.get(&url).header("Authorization", &auth).call(),
                (_, Some(b)) => self
                    .agent
                    .post(&url)
                    .header("Authorization", &auth)
                    .content_type("application/json")
                    .send(b.to_string()),
                (_, None) => self
                    .agent
                    .post(&url)
                    .header("Authorization", &auth)
                    .send_empty(),
            };
            let mut resp =
                sent.map_err(|e| DbError::Disconnected(format!("{}: {e}", self.base)))?;
            let status = resp.status().as_u16();
            let text = resp
                .body_mut()
                .with_config()
                .limit(BODY_LIMIT)
                .read_to_string()
                .map_err(|e| DbError::Disconnected(e.to_string()))?;
            if status == 401 && !retried {
                retried = true;
                if let Some(cache) = &self.auth.cache {
                    cache.clear();
                }
                continue;
            }
            if !(200..300).contains(&status) {
                let msg = error_message(&text);
                return Err(match status {
                    401 | 403 => DbError::Connect(format!("access denied ({status}): {msg}")),
                    404 => DbError::NotFound(msg),
                    _ => DbError::Query(format!("{status}: {msg}")),
                });
            }
            if text.trim().is_empty() {
                return Ok(Json::Null);
            }
            return serde_json::from_str(&text)
                .map_err(|e| DbError::Query(format!("unreadable answer: {e}")));
        }
    }
}

/// The `message` of an API error body, or the body itself.
pub(crate) fn error_message(text: &str) -> String {
    serde_json::from_str::<Json>(text)
        .ok()
        .and_then(|v| {
            v["message"]
                .as_str()
                .or_else(|| v["error_description"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| text.trim().chars().take(500).collect())
}

// ---- statements -------------------------------------------------------------------------------

/// The body of `POST /api/2.0/sql/statements`.
fn statement_body(
    warehouse: &str,
    sql: &str,
    catalog: Option<&str>,
    schema: Option<&str>,
    row_limit: Option<usize>,
) -> Json {
    let mut body = json!({
        "warehouse_id": warehouse,
        "statement": sql,
        "wait_timeout": "30s",
        "on_wait_timeout": "CONTINUE",
        "disposition": "INLINE",
        "format": "JSON_ARRAY",
    });
    if let Some(c) = catalog {
        body["catalog"] = json!(c);
    }
    if let Some(s) = schema {
        body["schema"] = json!(s);
    }
    if let Some(n) = row_limit {
        body["row_limit"] = json!(n);
    }
    body
}

/// The state of a statement, as the API names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Running,
    Succeeded,
    Failed,
    Canceled,
    Closed,
}

impl State {
    fn parse(s: &str) -> Option<State> {
        Some(match s {
            "PENDING" => State::Pending,
            "RUNNING" => State::Running,
            "SUCCEEDED" => State::Succeeded,
            "FAILED" => State::Failed,
            "CANCELED" => State::Canceled,
            "CLOSED" => State::Closed,
            _ => return None,
        })
    }

    fn is_terminal(self) -> bool {
        !matches!(self, State::Pending | State::Running)
    }
}

/// One answer of the statements API: the status, and when it succeeded the columns and the
/// first chunk of rows.
#[derive(Debug, Clone, PartialEq)]
struct Answer {
    id: String,
    state: State,
    error: Option<String>,
    columns: Vec<ColumnMeta>,
    /// The manifest's `type_name` of each column: how a cell is read.
    types: Vec<String>,
    rows: Vec<Vec<Value>>,
    next: Option<String>,
}

fn parse_answer(v: &Json) -> Result<Answer> {
    let id = v["statement_id"].as_str().unwrap_or_default().to_string();
    let state_text = v["status"]["state"].as_str().unwrap_or_default();
    let state = State::parse(state_text)
        .ok_or_else(|| DbError::Query(format!("unknown statement state `{state_text}`")))?;
    let error = v["status"]["error"]["message"].as_str().map(str::to_string);
    let mut columns = Vec::new();
    let mut types = Vec::new();
    if let Some(cols) = v["manifest"]["schema"]["columns"].as_array() {
        for c in cols {
            let name = c["name"].as_str().unwrap_or_default();
            let type_name = c["type_name"].as_str().unwrap_or("STRING");
            let type_text = c["type_text"].as_str().unwrap_or(type_name);
            columns.push(ColumnMeta::new(DbKind::Databricks, name, type_text));
            types.push(type_name.to_ascii_uppercase());
        }
    }
    let (rows, next) = parse_chunk(&v["result"], &columns, &types);
    Ok(Answer {
        id,
        state,
        error,
        columns,
        types,
        rows,
        next,
    })
}

/// The rows and the next-chunk link of a `result` object (or a chunk answer).
fn parse_chunk(
    result: &Json,
    columns: &[ColumnMeta],
    types: &[String],
) -> (Vec<Vec<Value>>, Option<String>) {
    let rows = result["data_array"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let cells = row.as_array().map(Vec::as_slice).unwrap_or_default();
                    columns
                        .iter()
                        .zip(types)
                        .enumerate()
                        .map(|(i, (meta, ty))| cell(cells.get(i).unwrap_or(&Json::Null), ty, meta))
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default();
    let next = result["next_chunk_internal_link"]
        .as_str()
        .map(str::to_string);
    (rows, next)
}

/// One `JSON_ARRAY` cell: a string, or `null`, read by the column's `type_name`.
fn cell(v: &Json, type_name: &str, meta: &ColumnMeta) -> Value {
    let text = match v {
        Json::Null => return Value::Null,
        Json::String(s) => s.clone(),
        other => other.to_string(),
    };
    match type_name {
        "BOOLEAN" => match text.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::Text(text),
        },
        "BYTE" | "TINYINT" | "SHORT" | "SMALLINT" | "INT" | "INTEGER" | "LONG" | "BIGINT" => text
            .parse()
            .map(Value::Int)
            .unwrap_or_else(|_| Value::Decimal(text)),
        "FLOAT" | "DOUBLE" | "REAL" => text.parse().map(Value::Float).unwrap_or(Value::Text(text)),
        "DECIMAL" => Value::Decimal(text),
        "BINARY" => base64::engine::general_purpose::STANDARD
            .decode(text.as_bytes())
            .map(Value::Bytes)
            .unwrap_or(Value::Text(text)),
        "DATE" | "TIMESTAMP" | "TIMESTAMP_NTZ" => canonical(text, meta),
        _ => Value::Text(text),
    }
}

// ---- cancel -----------------------------------------------------------------------------------

struct Cancel {
    http: Arc<Http>,
    /// The id of the statement being polled, once the first answer named it.
    running: Mutex<Option<String>>,
    /// A cancel arrived for the current call. The poll loop sends it when the id is known.
    requested: AtomicBool,
}

impl Cancel {
    fn send(&self, id: &str) -> Result<()> {
        self.http
            .call(
                "POST",
                &format!("/api/2.0/sql/statements/{id}/cancel"),
                None,
            )
            .map(|_| ())
    }
}

impl CancelHandle for Cancel {
    fn cancel(&self) -> Result<()> {
        self.requested.store(true, Ordering::SeqCst);
        let id = self
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match id {
            Some(id) => self.send(&id),
            None => Ok(()),
        }
    }
}

// ---- the connection ---------------------------------------------------------------------------

struct Databricks {
    http: Arc<Http>,
    warehouse: String,
    /// The catalog the connection opened on.
    home: Option<String>,
    /// The catalog sent with each statement.
    catalog: Option<String>,
    /// The default schema, sent while the catalog is the home one.
    schema: Option<String>,
    read_only: bool,
    cancel: Arc<Cancel>,
}

/// What one statement gave.
struct Outcome {
    columns: Vec<ColumnMeta>,
    rows: Vec<Vec<Value>>,
    truncated: bool,
}

impl Databricks {
    fn schema(&self) -> Option<&str> {
        (self.catalog == self.home)
            .then_some(self.schema.as_deref())
            .flatten()
    }

    /// Run one statement to the end: submit, poll, read every chunk (up to `limit` rows).
    fn run(
        &mut self,
        sql: &str,
        limit: Option<usize>,
        timeout: Option<Duration>,
    ) -> Result<Outcome> {
        let started = Instant::now();
        self.cancel.requested.store(false, Ordering::SeqCst);
        let body = statement_body(
            &self.warehouse,
            sql,
            self.catalog.as_deref(),
            self.schema(),
            limit.map(|n| n.saturating_add(1)),
        );
        let mut answer = parse_answer(&self.http.call(
            "POST",
            "/api/2.0/sql/statements",
            Some(&body),
        )?)?;
        *self
            .cancel
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(answer.id.clone());
        let result = self.finish(&mut answer, limit, timeout, started);
        *self
            .cancel
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        result
    }

    fn finish(
        &mut self,
        answer: &mut Answer,
        limit: Option<usize>,
        timeout: Option<Duration>,
        started: Instant,
    ) -> Result<Outcome> {
        let mut pause = Duration::from_millis(100);
        while !answer.state.is_terminal() {
            if self.cancel.requested.load(Ordering::SeqCst) {
                let _ = self.cancel.send(&answer.id);
                return Err(DbError::Cancelled);
            }
            if timeout.is_some_and(|t| started.elapsed() >= t) {
                let _ = self.cancel.send(&answer.id);
                return Err(DbError::Timeout);
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(1));
            let path = format!("/api/2.0/sql/statements/{}", answer.id);
            *answer = parse_answer(&self.http.call("GET", &path, None)?)?;
        }
        match answer.state {
            State::Succeeded => {}
            State::Canceled if self.cancel.requested.load(Ordering::SeqCst) => {
                return Err(DbError::Cancelled);
            }
            State::Canceled => return Err(DbError::Query("the statement was cancelled".into())),
            _ => {
                return Err(DbError::Query(answer.error.clone().unwrap_or_else(|| {
                    format!("the statement ended {:?}", answer.state)
                })));
            }
        }
        let mut rows = std::mem::take(&mut answer.rows);
        let mut next = answer.next.take();
        while let Some(link) = next {
            if limit.is_some_and(|n| rows.len() > n) {
                break;
            }
            if self.cancel.requested.load(Ordering::SeqCst) {
                return Err(DbError::Cancelled);
            }
            let chunk = self.http.call("GET", &link, None)?;
            let (more, link) = parse_chunk(&chunk, &answer.columns, &answer.types);
            rows.extend(more);
            next = link;
        }
        let truncated = limit.is_some_and(|n| rows.len() > n);
        if let Some(n) = limit {
            rows.truncate(n);
        }
        Ok(Outcome {
            columns: std::mem::take(&mut answer.columns),
            rows,
            truncated,
        })
    }

    /// A catalog statement: unlogged, read-write path, every row.
    fn catalog_query(&mut self, sql: &str) -> Result<ResultSet> {
        let o = self.run(sql, None, None)?;
        Ok(ResultSet {
            columns: o.columns,
            rows: o.rows,
            truncated: false,
        })
    }

    /// The text of every cell of a catalog statement.
    fn catalog_rows(&mut self, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
        let rs = self.catalog_query(sql)?;
        Ok(rs
            .rows
            .into_iter()
            .map(|r| {
                r.into_iter()
                    .map(|v| (!v.is_null()).then(|| v.to_string()))
                    .collect()
            })
            .collect())
    }

    /// Refuse a statement the read-only check does not allow.
    fn guard(&self, sql: &str, opts: &ExecOptions) -> Result<()> {
        if !(opts.read_only || self.read_only) {
            return Ok(());
        }
        let verdict = check_read_only(sql, Dialect::Databricks);
        match verdict.violations().first() {
            None => Ok(()),
            Some(v) => Err(DbError::ReadOnly(v.message.clone())),
        }
    }
}

/// `'…'` with Databricks escapes.
fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn table_kind(table_type: &str) -> ObjectKind {
    match table_type {
        "VIEW" | "MATERIALIZED_VIEW" => ObjectKind::View,
        _ => ObjectKind::Table,
    }
}

impl Connection for Databricks {
    fn kind(&self) -> DbKind {
        DbKind::Databricks
    }

    fn ping(&mut self) -> Result<()> {
        self.catalog_query("SELECT 1").map(|_| ())
    }

    fn databases(&mut self) -> Result<Vec<String>> {
        let mut names: Vec<String> = self
            .catalog_rows("SHOW CATALOGS")?
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .collect();
        names.sort();
        Ok(names)
    }

    fn schemas(&mut self, database: &str) -> Result<Vec<String>> {
        let cat = database_or_current(self.catalog.clone(), database)?;
        let sql = format!("SHOW SCHEMAS IN {}", quote_ident(DbKind::Databricks, &cat));
        let mut names: Vec<String> = self
            .catalog_rows(&sql)?
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .filter(|s| s != "information_schema")
            .collect();
        names.sort();
        Ok(names)
    }

    fn objects(&mut self, database: &str, schema: Option<&str>) -> Result<Vec<DbObject>> {
        let cat = database_or_current(self.catalog.clone(), database)?;
        let schema = schema.unwrap_or("default");
        let sql = format!(
            "SELECT table_name, table_type, comment FROM {}.information_schema.tables \
             WHERE table_schema = {} ORDER BY table_name",
            quote_ident(DbKind::Databricks, &cat),
            lit(schema)
        );
        let tables = self.catalog_rows(&sql)?;
        // Unity Catalog only: another catalog has no such view, and lists its tables.
        let functions = self
            .catalog_rows(&format!(
                "SELECT routine_name, comment FROM {}.information_schema.routines \
                 WHERE routine_schema = {} ORDER BY routine_name",
                quote_ident(DbKind::Databricks, &cat),
                lit(schema)
            ))
            .unwrap_or_default();
        let functions = functions.into_iter().filter_map(|r| {
            let mut it = r.into_iter();
            Some(DbObject {
                kind: ObjectKind::Function,
                name: it.next().flatten()?,
                schema: Some(schema.to_string()),
                database: Some(cat.clone()),
                target: None,
                comment: it.next().flatten().filter(|c| !c.is_empty()),
                approx_rows: None,
                args: None,
            })
        });
        Ok(tables
            .into_iter()
            .filter_map(|r| {
                let mut it = r.into_iter();
                let name = it.next().flatten()?;
                let kind = table_kind(it.next().flatten().as_deref().unwrap_or(""));
                Some(DbObject {
                    kind,
                    name,
                    schema: Some(schema.to_string()),
                    database: Some(cat.clone()),
                    target: None,
                    comment: it.next().flatten().filter(|c| !c.is_empty()),
                    approx_rows: None,
                    args: None,
                })
            })
            .chain(functions)
            .collect())
    }

    fn columns(&mut self, table: &TableRef) -> Result<Vec<ColumnMeta>> {
        let cat = database_or_current(
            self.catalog.clone(),
            table.database.as_deref().unwrap_or(""),
        )?;
        let schema = table.schema.as_deref().unwrap_or("default");
        let is = format!(
            "{}.information_schema",
            quote_ident(DbKind::Databricks, &cat)
        );
        let sql = format!(
            "SELECT column_name, full_data_type, is_nullable, column_default, is_identity, \
               is_generated \
             FROM {is}.columns WHERE table_schema = {} AND table_name = {} \
             ORDER BY ordinal_position",
            lit(schema),
            lit(&table.name)
        );
        let rows = self.catalog_rows(&sql)?;
        if rows.is_empty() {
            return Err(DbError::NotFound(format!(
                "table {cat}.{schema}.{}",
                table.name
            )));
        }
        let pk_sql = format!(
            "SELECT k.column_name FROM {is}.key_column_usage k JOIN {is}.table_constraints t \
               ON t.constraint_schema = k.constraint_schema \
              AND t.constraint_name = k.constraint_name \
             WHERE t.constraint_type = 'PRIMARY KEY' AND k.table_schema = {} \
               AND k.table_name = {}",
            lit(schema),
            lit(&table.name)
        );
        // An older workspace without the constraint views still lists the columns.
        let pk: Vec<String> = self
            .catalog_rows(&pk_sql)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .collect();
        Ok(rows
            .into_iter()
            .map(|r| {
                let at = |i: usize| r.get(i).cloned().flatten();
                let name = at(0).unwrap_or_default();
                let mut c = ColumnMeta::new(DbKind::Databricks, &name, &at(1).unwrap_or_default());
                c.nullable = at(2).as_deref() != Some("NO");
                c.default = at(3).filter(|d| !d.is_empty());
                c.auto_increment = at(4).as_deref() == Some("YES");
                c.computed = at(5).as_deref() == Some("ALWAYS");
                c.is_pk = pk.contains(&name);
                c
            })
            .collect())
    }

    fn use_database(&mut self, db: &str) -> Result<()> {
        let sql = format!("SHOW SCHEMAS IN {}", quote_ident(DbKind::Databricks, db));
        match self.catalog_query(&sql) {
            Ok(_) => {
                self.catalog = Some(db.to_string());
                Ok(())
            }
            Err(DbError::Query(m)) => Err(DbError::NotFound(format!("catalog {db}: {m}"))),
            Err(e) => Err(e),
        }
    }

    fn current_database(&self) -> Option<String> {
        self.catalog.clone()
    }

    fn home_database(&self) -> Option<String> {
        self.home.clone()
    }

    fn query_with(&mut self, sql: &str, opts: &ExecOptions) -> Result<ResultSet> {
        let started = Instant::now();
        let read_only = opts.read_only || self.read_only;
        let result = self.guard(sql, opts).and_then(|()| {
            self.run(sql, opts.row_limit, opts.timeout)
                .map(|o| ResultSet {
                    columns: o.columns,
                    rows: o.rows,
                    truncated: o.truncated,
                })
        });
        log_statement(
            DbKind::Databricks,
            "query",
            loggable(sql, opts),
            read_only,
            started,
            result,
        )
    }

    fn execute_with(&mut self, sql: &str, opts: &ExecOptions) -> Result<ExecOutcome> {
        let started = Instant::now();
        let read_only = opts.read_only || self.read_only;
        let result = self.guard(sql, opts).and_then(|()| {
            self.run(sql, None, opts.timeout).map(|o| ExecOutcome {
                rows_affected: rows_affected(&o.columns, &o.rows),
            })
        });
        log_statement(
            DbKind::Databricks,
            "execute",
            loggable(sql, opts),
            read_only,
            started,
            result,
        )
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn cancel_handle(&self) -> Option<Arc<dyn CancelHandle>> {
        Some(self.cancel.clone())
    }

    fn explain(&mut self, sql: &str, analyze: bool) -> Result<Plan> {
        if analyze {
            return Err(DbError::Unsupported(
                "Databricks SQL has no EXPLAIN ANALYZE: use the query profile".into(),
            ));
        }
        let started = Instant::now();
        let text = format!("EXPLAIN {}", strip_terminator(sql));
        let result = self.catalog_query(&text).map(|rs| {
            let raw = rs
                .rows
                .iter()
                .filter_map(|r| r.first())
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            Plan {
                root: text_plan(&raw),
                raw,
                format: PlanFormat::Text,
            }
        });
        log_statement(
            DbKind::Databricks,
            "explain",
            sql,
            self.read_only,
            started,
            result,
        )
    }

    fn parts(
        &mut self,
        database: &str,
        schema: Option<&str>,
        table: Option<&str>,
    ) -> Result<Vec<(String, TablePart)>> {
        let cat = database_or_current(self.catalog.clone(), database)?;
        parts::read(DbKind::Databricks, &cat, schema, table, |sql| {
            self.catalog_rows(sql)
        })
    }

    fn structure(&mut self, database: &str, scope: &StructureScope) -> Result<Structure> {
        let cat = database_or_current(self.catalog.clone(), database)?;
        structure::introspect(DbKind::Databricks, &cat, scope, |sql| {
            self.catalog_rows(sql)
        })
    }
}

/// `num_affected_rows` of a DML answer, `0` when the answer has none.
fn rows_affected(columns: &[ColumnMeta], rows: &[Vec<Value>]) -> u64 {
    let Some(i) = columns.iter().position(|c| c.name == "num_affected_rows") else {
        return 0;
    };
    match rows.first().and_then(|r| r.get(i)) {
        Some(Value::Int(n)) => u64::try_from(*n).unwrap_or(0),
        Some(v) => v.to_string().parse().unwrap_or(0),
        None => 0,
    }
}

/// The physical plan text as a tree: one node per operator line (`+- `, `:- ` prefixes), nested
/// by indent. Lines before `== Physical Plan ==` are skipped when that header is present.
fn text_plan(raw: &str) -> PlanNode {
    let body = raw
        .split_once("== Physical Plan ==")
        .map_or(raw, |(_, b)| b);
    let mut root = PlanNode::new("Physical Plan");
    // (depth, path of child indexes from the root)
    let mut stack: Vec<(usize, Vec<usize>)> = Vec::new();
    for line in body.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with("==") {
            continue;
        }
        let trimmed = line.trim_start_matches([' ', ':', '+', '-']);
        let depth = line.len() - trimmed.len();
        while stack.last().is_some_and(|(d, _)| *d >= depth) {
            stack.pop();
        }
        let path = stack.last().map(|(_, p)| p.clone()).unwrap_or_default();
        let mut parent = &mut root;
        for &i in &path {
            parent = &mut parent.children[i];
        }
        parent.children.push(PlanNode::new(trimmed.trim()));
        let mut child = path;
        child.push(parent.children.len() - 1);
        stack.push((depth, child));
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::ReadOnlyRule;

    /// A recorded `SUCCEEDED` answer of `POST /api/2.0/sql/statements` (ids shortened).
    const SAMPLE: &str = r#"{
      "statement_id": "01ef-abc",
      "status": {"state": "SUCCEEDED"},
      "manifest": {
        "format": "JSON_ARRAY",
        "schema": {"column_count": 9, "columns": [
          {"name": "id", "type_text": "BIGINT", "type_name": "LONG", "position": 0},
          {"name": "name", "type_text": "STRING", "type_name": "STRING", "position": 1},
          {"name": "price", "type_text": "DECIMAL(10,2)", "type_name": "DECIMAL", "position": 2,
           "type_precision": 10, "type_scale": 2},
          {"name": "ok", "type_text": "BOOLEAN", "type_name": "BOOLEAN", "position": 3},
          {"name": "day", "type_text": "DATE", "type_name": "DATE", "position": 4},
          {"name": "at", "type_text": "TIMESTAMP", "type_name": "TIMESTAMP", "position": 5},
          {"name": "ratio", "type_text": "DOUBLE", "type_name": "DOUBLE", "position": 6},
          {"name": "blob", "type_text": "BINARY", "type_name": "BINARY", "position": 7},
          {"name": "tags", "type_text": "ARRAY<STRING>", "type_name": "ARRAY", "position": 8}
        ]},
        "total_chunk_count": 2,
        "chunks": [{"chunk_index": 0, "row_offset": 0, "row_count": 2}],
        "total_row_count": 3,
        "truncated": false
      },
      "result": {
        "chunk_index": 0, "row_offset": 0, "row_count": 2,
        "next_chunk_index": 1,
        "next_chunk_internal_link": "/api/2.0/sql/statements/01ef-abc/result/chunks/1",
        "data_array": [
          ["1", "a'b", "12.50", "true", "2024-05-01", "2024-05-01T10:20:30.123Z", "0.5", "AQI=", "[\"x\",\"y\"]"],
          ["2", null, null, "false", null, null, "NaN", null, null]
        ]
      }
    }"#;

    #[test]
    fn an_entra_token_goes_only_to_an_azure_workspace() {
        assert!(cfgx::takes_azure_token("adb-1.2.azuredatabricks.net"));
        assert!(!cfgx::takes_azure_token("xxx.cloud.databricks.com"));
        assert!(!cfgx::takes_azure_token("azuredatabricks.net.evil.example"));
        let never: TokenSource = Arc::new(|| panic!("a refused host must never get a token"));
        let cfg = |auth: &str| {
            let mut cfg = ConnectionConfig::new(DbKind::Databricks);
            cfg.host = Some("evil.example".into());
            cfg.params
                .insert(cfgx::HTTP_PATH.into(), "/sql/1.0/warehouses/abc".into());
            cfg.params.insert(cfgx::AUTH.into(), auth.into());
            cfg
        };
        for (auth, token) in [("azure_cli", None), ("entra", Some(never.clone()))] {
            let error = open(&cfg(auth), token).err().expect("refused");
            assert!(
                error
                    .to_string()
                    .contains("not an Azure Databricks workspace"),
                "{auth}: {error}"
            );
        }
    }

    #[test]
    fn statement_body_carries_the_warehouse_and_the_options() {
        let b = statement_body("wh1", "SELECT 1", Some("main"), Some("sales"), Some(101));
        assert_eq!(
            b,
            json!({
                "warehouse_id": "wh1",
                "statement": "SELECT 1",
                "wait_timeout": "30s",
                "on_wait_timeout": "CONTINUE",
                "disposition": "INLINE",
                "format": "JSON_ARRAY",
                "catalog": "main",
                "schema": "sales",
                "row_limit": 101,
            })
        );
        let b = statement_body("wh1", "SELECT 1", None, None, None);
        assert!(b.get("catalog").is_none() && b.get("schema").is_none());
        assert!(b.get("row_limit").is_none());
    }

    #[test]
    fn a_json_array_answer_maps_to_typed_values() {
        let a = parse_answer(&serde_json::from_str(SAMPLE).expect("json")).expect("answer");
        assert_eq!(a.id, "01ef-abc");
        assert_eq!(a.state, State::Succeeded);
        assert_eq!(
            a.next.as_deref(),
            Some("/api/2.0/sql/statements/01ef-abc/result/chunks/1")
        );
        let names: Vec<&str> = a.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "id", "name", "price", "ok", "day", "at", "ratio", "blob", "tags"
            ]
        );
        assert_eq!(a.columns[2].native_type, "DECIMAL(10,2)");
        assert_eq!(
            a.columns[2].data_type,
            crate::value::DataType::Decimal {
                precision: Some(10),
                scale: Some(2)
            }
        );
        let r0 = &a.rows[0];
        assert_eq!(r0[0], Value::Int(1));
        assert_eq!(r0[1], Value::Text("a'b".into()));
        assert_eq!(r0[2], Value::Decimal("12.50".into()));
        assert_eq!(r0[3], Value::Bool(true));
        assert_eq!(r0[4], Value::Date("2024-05-01".into()));
        assert_eq!(r0[5], Value::DateTimeTz("2024-05-01 10:20:30.123Z".into()));
        assert_eq!(r0[6], Value::Float(0.5));
        assert_eq!(r0[7], Value::Bytes(vec![1, 2]));
        assert_eq!(r0[8], Value::Text("[\"x\",\"y\"]".into()));
        let r1 = &a.rows[1];
        assert_eq!(r1[1], Value::Null);
        assert_eq!(r1[3], Value::Bool(false));
        assert!(matches!(r1[6], Value::Float(f) if f.is_nan()));
    }

    #[test]
    fn a_chunk_answer_and_a_failure() {
        let a = parse_answer(&serde_json::from_str(SAMPLE).expect("json")).expect("answer");
        let chunk = json!({
            "chunk_index": 1, "row_offset": 2, "row_count": 1,
            "data_array": [["3", "c", "1", "true", null, null, "1", null, null]]
        });
        let (rows, next) = parse_chunk(&chunk, &a.columns, &a.types);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], Value::Int(3));
        assert_eq!(next, None);

        let failed = json!({
            "statement_id": "x",
            "status": {"state": "FAILED", "error": {
                "error_code": "BAD_REQUEST",
                "message": "[TABLE_OR_VIEW_NOT_FOUND] The table `t` cannot be found."
            }}
        });
        let f = parse_answer(&failed).expect("answer");
        assert_eq!(f.state, State::Failed);
        assert!(
            f.error
                .as_deref()
                .is_some_and(|m| m.contains("TABLE_OR_VIEW_NOT_FOUND"))
        );
        assert!(f.rows.is_empty() && f.columns.is_empty());

        let running = json!({"statement_id": "y", "status": {"state": "RUNNING"}});
        assert!(!parse_answer(&running).expect("answer").state.is_terminal());
        assert!(parse_answer(&json!({"status": {"state": "WHAT"}})).is_err());
    }

    #[test]
    fn affected_rows_come_from_the_dml_answer() {
        let cols = vec![
            ColumnMeta::new(DbKind::Databricks, "num_affected_rows", "BIGINT"),
            ColumnMeta::new(DbKind::Databricks, "num_inserted_rows", "BIGINT"),
        ];
        assert_eq!(
            rows_affected(&cols, &[vec![Value::Int(7), Value::Int(7)]]),
            7
        );
        assert_eq!(rows_affected(&[], &[]), 0);
    }

    #[test]
    fn token_and_error_bodies() {
        let (t, life) = parse_token_response(
            r#"{"access_token":"eyJ","token_type":"Bearer","expires_in":3600}"#,
            "access_token",
            "expires_in",
        )
        .expect("token");
        assert_eq!((t.as_str(), life), ("eyJ", Duration::from_secs(3600)));
        assert!(parse_token_response("{}", "access_token", "expires_in").is_err());
        assert_eq!(
            error_message(r#"{"error_code":"PERMISSION_DENIED","message":"no access"}"#),
            "no access"
        );
        assert_eq!(error_message("plain text"), "plain text");
    }

    #[test]
    fn the_token_cache_refetches_after_a_clear() {
        let n = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let m = n.clone();
        let auth = cached(move || {
            let k = m.fetch_add(1, Ordering::SeqCst);
            Ok((format!("t{k}"), Duration::from_secs(3600)))
        });
        assert_eq!((auth.source)(), Ok("t0".to_string()));
        assert_eq!((auth.source)(), Ok("t0".to_string()));
        auth.cache.as_ref().expect("cache").clear();
        assert_eq!((auth.source)(), Ok("t1".to_string()));
    }

    #[test]
    fn the_read_only_guard_runs_the_databricks_dialect() {
        let ok = |sql: &str| check_read_only(sql, Dialect::Databricks).is_allowed();
        assert!(ok("SELECT * FROM main.sales.orders WHERE id = 1"));
        assert!(ok("SELECT `my col`, date_trunc('DAY', at) FROM t LIMIT 10"));
        assert!(ok("SELECT 'it\\'s' AS s"));
        assert!(!ok("DELETE FROM t WHERE id = 1"));
        assert!(!ok("INSERT INTO t VALUES (1)"));
        assert!(!ok("CREATE TABLE t (id INT)"));
        assert!(!ok("SELECT 1; DROP TABLE t"));
        assert!(!ok("SELECT reflect('java.lang.Thread', 'sleep', 1000)"));
        let v = check_read_only("UPDATE t SET a = 1", Dialect::Databricks);
        assert_eq!(v.violations()[0].rule, ReadOnlyRule::StatementKind);
    }

    #[test]
    fn statements_split_on_the_databricks_dialect() {
        let a = crate::sql::analyze(
            "SELECT 'a;b\\'c' FROM `t;x`; DELETE FROM t",
            Dialect::Databricks,
        );
        assert_eq!(a.statements.len(), 2);
        assert!(a.mutates());
    }

    #[test]
    fn plan_text_becomes_a_tree() {
        let raw = "== Physical Plan ==\nAdaptiveSparkPlan isFinalPlan=false\n+- Project [id#1]\n   +- Filter (id#1 > 1)\n      +- FileScan parquet [id#1]\n   :- Other";
        let root = text_plan(raw);
        assert_eq!(root.children.len(), 1);
        let top = &root.children[0];
        assert_eq!(top.label, "AdaptiveSparkPlan isFinalPlan=false");
        assert_eq!(top.children[0].label, "Project [id#1]");
        assert_eq!(root.count(), 6);
    }

    #[test]
    fn identifiers_and_literals() {
        assert_eq!(lit("a'b\\c"), "'a\\'b\\\\c'");
        assert_eq!(table_kind("VIEW"), ObjectKind::View);
        assert_eq!(table_kind("MANAGED"), ObjectKind::Table);
        assert_eq!(quote_ident(DbKind::Databricks, "a`b"), "`a``b`");
    }
}
