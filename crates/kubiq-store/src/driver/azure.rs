//! `kubiq.azure-blob`: Azure Blob Storage over REST. An ADLS Gen2 account works through its Blob
//! endpoint.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::ops::Range;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::common::{
    self, Endpoint, Resp, encode, hmac256, http_date, iso_ext, param, parse_http_date, query_string,
};
use crate::cred::{Credential, TokenSource};
use crate::model::{
    Entry, EntryKind, Listing, ObjMeta, ObjRef, ObjectStore, PutMeta, Result, Root, StoreError,
};
use crate::spec::{
    AuthKind, AuthOption, Caps, DriverSpec, FieldKind, FieldSpec, Params, SecretPart,
};

pub const ID: &str = "kubiq.azure-blob";

/// The REST version every request names.
const VERSION: &str = "2023-11-03";

/// The token audience of Azure Storage.
pub const RESOURCE: &str = "https://storage.azure.com";

/// A cached token is renewed this many seconds before it expires.
const EARLY: i64 = 120;

/// The host suffixes a bearer token (Entra, Azure CLI, service principal) may go to: the blob
/// and Data Lake endpoints of the public, China and US Government clouds, and the Azure DNS zone
/// endpoints. The endpoint comes from the shared `data.toml`, so any other host is refused: a
/// committed file must not make this machine send its Azure sign-in elsewhere (`D291`).
const TOKEN_HOSTS: &[&str] = &[
    "blob.core.windows.net",
    "dfs.core.windows.net",
    "blob.storage.azure.net",
    "dfs.storage.azure.net",
    "blob.core.chinacloudapi.cn",
    "dfs.core.chinacloudapi.cn",
    "blob.core.usgovcloudapi.net",
    "dfs.core.usgovcloudapi.net",
];

/// Whether `authority` (a host, with or without a port) is a subdomain of a [`TOKEN_HOSTS`]
/// suffix.
fn takes_token(authority: &str) -> bool {
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(h, _)| h)
        .trim_end_matches('.')
        .to_ascii_lowercase();
    TOKEN_HOSTS.iter().any(|s| {
        host.strip_suffix(s)
            .is_some_and(|p| p.ends_with('.') && p.len() > 1)
    })
}

pub fn spec() -> DriverSpec {
    let f = |key: &str, label: &str, required: bool, default: Option<&str>, help: &str| FieldSpec {
        key: key.into(),
        label: label.into(),
        kind: FieldKind::Text,
        required,
        default: default.map(str::to_string),
        help: Some(help.into()),
    };
    let part = |key: &str, label: &str, masked: bool| SecretPart {
        key: key.into(),
        label: label.into(),
        masked,
    };
    let secret = |id: &str, label: &str, parts: Vec<SecretPart>| AuthOption {
        id: id.into(),
        label: label.into(),
        kind: AuthKind::Secret { parts },
    };
    DriverSpec {
        id: ID.into(),
        label: "Azure Blob Storage".into(),
        caps: Caps {
            write: true,
            server_copy: true,
            presign: true,
            real_dirs: false,
            many_roots: true,
        },
        fields: vec![
            f(
                "account",
                "Storage account",
                true,
                None,
                "The account name, without .blob.core.windows.net.",
            ),
            f(
                "endpoint_suffix",
                "Endpoint suffix",
                false,
                Some("core.windows.net"),
                "Change it only for a sovereign cloud.",
            ),
            f(
                "container",
                "Container",
                false,
                None,
                "Show only this container. Set it when the credential cannot list containers.",
            ),
        ],
        auth: vec![
            AuthOption {
                id: "entra".into(),
                label: "Kubiq connection (Microsoft Entra or named Azure CLI)".into(),
                kind: AuthKind::Connection {
                    provider: "entra".into(),
                    resource: RESOURCE.into(),
                },
            },
            secret(
                "key",
                "Account key",
                vec![part("account_key", "Account key", true)],
            ),
            secret("sas", "SAS token", vec![part("sas", "SAS token", true)]),
            secret(
                "connection_string",
                "Connection string",
                vec![part("connection_string", "Connection string", true)],
            ),
            secret(
                "service_principal",
                "Service principal",
                vec![
                    part("tenant_id", "Tenant ID", false),
                    part("client_id", "Client ID", false),
                    part("client_secret", "Client secret", true),
                ],
            ),
            AuthOption {
                id: "azure_cli".into(),
                label: "Azure CLI (this machine's sign-in)".into(),
                kind: AuthKind::Ambient {
                    chain: "Azure CLI (az account get-access-token)".into(),
                },
            },
        ],
    }
}

/// A token and its expiry, Unix seconds.
type Cached = Option<(String, i64)>;

enum Auth {
    Anonymous,
    Key(Vec<u8>),
    /// The SAS query, without a leading `?`.
    Sas(String),
    Bearer(Box<dyn TokenSource>),
    Principal {
        tenant: String,
        client_id: String,
        secret: String,
        cache: Cached,
    },
    Cli {
        cache: Cached,
    },
}

pub struct Azure {
    agent: ureq::Agent,
    account: String,
    base: Endpoint,
    container: Option<String>,
    auth: Auth,
}

pub fn connect(params: &Params, cred: Credential) -> Result<Box<dyn ObjectStore>> {
    let mut account = param(params, "account").map(str::to_string);
    let suffix = param(params, "endpoint_suffix")
        .unwrap_or("core.windows.net")
        .to_string();
    let mut blob_endpoint = None;
    let mut scheme = "https".to_string();
    let key = |k: &str| {
        STANDARD
            .decode(k.trim())
            .map_err(|_| StoreError::Config("the account key is not base64".into()))
    };
    let auth = match cred {
        Credential::None => Auth::Anonymous,
        Credential::Bearer(src) => Auth::Bearer(src),
        Credential::Ambient => Auth::Cli { cache: None },
        Credential::Secret(parts) => {
            let get = |k: &str| {
                parts
                    .get(k)
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            };
            if let Some(cs) = get("connection_string") {
                let cs = ConnString::parse(&cs);
                if let Some(a) = cs.account {
                    account = Some(a);
                }
                if let Some(p) = cs.protocol {
                    scheme = p;
                }
                let suffix = cs.suffix.unwrap_or(suffix.clone());
                blob_endpoint = cs.blob_endpoint.or_else(|| {
                    account
                        .as_ref()
                        .map(|a| format!("{scheme}://{a}.blob.{suffix}"))
                });
                match (cs.key, cs.sas) {
                    (Some(k), _) => Auth::Key(key(&k)?),
                    (None, Some(s)) => Auth::Sas(s.trim_start_matches('?').to_string()),
                    (None, None) => {
                        return Err(StoreError::Config(
                            "the connection string has no AccountKey and no SharedAccessSignature"
                                .into(),
                        ));
                    }
                }
            } else if let Some(k) = get("account_key") {
                Auth::Key(key(&k)?)
            } else if let Some(s) = get("sas") {
                Auth::Sas(s.trim_start_matches('?').to_string())
            } else if let (Some(tenant), Some(client_id), Some(secret)) =
                (get("tenant_id"), get("client_id"), get("client_secret"))
            {
                Auth::Principal {
                    tenant,
                    client_id,
                    secret,
                    cache: None,
                }
            } else {
                return Err(StoreError::Config(
                    "the secret has no part this driver knows".into(),
                ));
            }
        }
        other => {
            return Err(StoreError::Config(format!(
                "Azure Blob Storage does not take {other:?}"
            )));
        }
    };
    let account =
        account.ok_or_else(|| StoreError::Config("the storage account is empty".into()))?;
    let base = match blob_endpoint {
        Some(e) => Endpoint::parse(&e)?,
        None => Endpoint::parse(&format!("https://{account}.blob.{suffix}"))?,
    };
    let bearer = matches!(
        auth,
        Auth::Bearer(_) | Auth::Principal { .. } | Auth::Cli { .. }
    );
    if bearer && (base.scheme != "https" || !takes_token(&base.host)) {
        return Err(StoreError::Config(format!(
            "{} is not an Azure Storage endpoint: Kubiq sends a Microsoft Entra token only to \
             https://<account>.blob.core.windows.net and the other Azure clouds' endpoints",
            base.host
        )));
    }
    Ok(Box::new(Azure {
        agent: common::agent(),
        account,
        base,
        container: param(params, "container").map(str::to_string),
        auth,
    }))
}

/// The parts of a storage connection string this driver reads.
#[derive(Debug, Default, PartialEq, Eq)]
struct ConnString {
    account: Option<String>,
    key: Option<String>,
    suffix: Option<String>,
    sas: Option<String>,
    blob_endpoint: Option<String>,
    protocol: Option<String>,
}

impl ConnString {
    fn parse(s: &str) -> ConnString {
        let mut out = ConnString::default();
        for item in s.split(';') {
            let Some((k, v)) = item.split_once('=') else {
                continue;
            };
            let v = Some(v.trim().to_string()).filter(|v| !v.is_empty());
            match k.trim().to_ascii_lowercase().as_str() {
                "accountname" => out.account = v,
                "accountkey" => out.key = v,
                "endpointsuffix" => out.suffix = v,
                "sharedaccesssignature" => out.sas = v,
                "blobendpoint" => out.blob_endpoint = v,
                "defaultendpointsprotocol" => out.protocol = v.map(|p| p.to_ascii_lowercase()),
                _ => {}
            }
        }
        out
    }
}

/// The SharedKey string to sign (`Authorize with Shared Key`, version 2009-09-19 and later).
/// `path` is the encoded URL path; `query` holds decoded pairs; `headers` the request headers.
fn shared_key_string(
    method: &str,
    account: &str,
    path: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    content_length: usize,
) -> String {
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default()
    };
    let length = if content_length == 0 {
        String::new()
    } else {
        content_length.to_string()
    };
    let mut out = format!(
        "{method}\n{}\n{}\n{length}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
        get("content-encoding"),
        get("content-language"),
        get("content-md5"),
        get("content-type"),
        get("date"),
        get("if-modified-since"),
        get("if-match"),
        get("if-none-match"),
        get("if-unmodified-since"),
        get("range"),
    );
    let mut ms: Vec<(String, String)> = headers
        .iter()
        .filter(|(k, _)| k.to_ascii_lowercase().starts_with("x-ms-"))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    ms.sort();
    for (k, v) in ms {
        out.push_str(&format!("{k}:{v}\n"));
    }
    out.push_str(&format!("/{account}{path}"));
    let mut q: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();
    q.sort();
    for (k, v) in q {
        out.push_str(&format!("\n{k}:{v}"));
    }
    out
}

/// A read-only service SAS for one blob, signed with the account key (version 2020-12-06 layout).
fn service_sas(
    account: &str,
    key: &[u8],
    container: &str,
    blob: &str,
    expiry: i64,
    http: bool,
) -> String {
    let se = iso_ext(expiry);
    let spr = if http { "https,http" } else { "https" };
    let resource = format!("/blob/{account}/{container}/{blob}");
    // sp, st, se, resource, si, sip, spr, sv, sr, snapshot, ses, rscc, rscd, rsce, rscl, rsct.
    let fields = [
        "r", "", &se, &resource, "", "", spr, VERSION, "b", "", "", "", "", "", "", "",
    ];
    let sig = STANDARD.encode(hmac256(key, fields.join("\n").as_bytes()));
    query_string(&[
        ("sv".into(), VERSION.into()),
        ("sr".into(), "b".into()),
        ("sp".into(), "r".into()),
        ("se".into(), se),
        ("spr".into(), spr.into()),
        ("sig".into(), sig),
    ])
}

/// The decoded pairs of a query string.
#[cfg(test)]
fn query_pairs(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (common::decode(k), common::decode(v)),
            None => (common::decode(p), String::new()),
        })
        .collect()
}

fn fresh(cache: &Cached) -> Option<String> {
    cache
        .as_ref()
        .filter(|(_, exp)| exp - EARLY > common::now())
        .map(|(t, _)| t.clone())
}

impl Azure {
    fn is_bearer(&self) -> bool {
        matches!(
            self.auth,
            Auth::Bearer(_) | Auth::Principal { .. } | Auth::Cli { .. }
        )
    }

    /// A bearer token, or `None` for a credential that signs instead. `renew` drops a cached one.
    fn token(&mut self, renew: bool) -> Result<Option<String>> {
        match &mut self.auth {
            Auth::Bearer(src) => src.token().map(Some),
            Auth::Principal {
                tenant,
                client_id,
                secret,
                cache,
            } => {
                if renew {
                    *cache = None;
                }
                if let Some(t) = fresh(cache) {
                    return Ok(Some(t));
                }
                let got = principal_token(&self.agent, tenant, client_id, secret)?;
                *cache = Some(got.clone());
                Ok(Some(got.0))
            }
            Auth::Cli { cache } => {
                if renew {
                    *cache = None;
                }
                if let Some(t) = fresh(cache) {
                    return Ok(Some(t));
                }
                let got = cli_token()?;
                *cache = Some(got.clone());
                Ok(Some(got.0))
            }
            _ => Ok(None),
        }
    }

    /// The encoded URL path of a container and blob; no container is the account itself.
    fn path(&self, container: Option<&str>, blob: &str) -> String {
        match container {
            None => format!("{}/", self.base.path),
            Some(c) if blob.is_empty() => format!("{}/{}", self.base.path, encode(c, false)),
            Some(c) => format!(
                "{}/{}/{}",
                self.base.path,
                encode(c, false),
                encode(blob, true)
            ),
        }
    }

    fn url(&self, path: &str, query: &[(String, String)]) -> String {
        let mut q = query_string(query);
        if let Auth::Sas(sas) = &self.auth {
            if !q.is_empty() {
                q.push('&');
            }
            q.push_str(sas);
        }
        let base = format!("{}://{}{path}", self.base.scheme, self.base.host);
        if q.is_empty() {
            base
        } else {
            format!("{base}?{q}")
        }
    }

    fn call(
        &mut self,
        method: &str,
        container: Option<&str>,
        blob: &str,
        query: &[(String, String)],
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) -> Result<Resp> {
        let resp = self.call_once(
            method,
            container,
            blob,
            query,
            headers.clone(),
            body.clone(),
            false,
        )?;
        if resp.status().as_u16() == 401 && self.is_bearer() {
            return self.call_once(method, container, blob, query, headers, body, true);
        }
        Ok(resp)
    }

    #[allow(clippy::too_many_arguments)]
    fn call_once(
        &mut self,
        method: &str,
        container: Option<&str>,
        blob: &str,
        query: &[(String, String)],
        mut headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
        renew: bool,
    ) -> Result<Resp> {
        let path = self.path(container, blob);
        headers.push(("x-ms-date".into(), http_date(common::now())));
        headers.push(("x-ms-version".into(), VERSION.into()));
        if let Some(t) = self.token(renew)? {
            headers.push(("authorization".into(), format!("Bearer {t}")));
        }
        if let Auth::Key(key) = &self.auth {
            let len = body.as_ref().map_or(0, Vec::len);
            let sts = shared_key_string(method, &self.account, &path, query, &headers, len);
            let sig = STANDARD.encode(hmac256(key, sts.as_bytes()));
            headers.push((
                "authorization".into(),
                format!("SharedKey {}:{sig}", self.account),
            ));
        }
        let url = self.url(&path, query);
        common::send(&self.agent, method, &url, &headers, body)
    }

    fn list_containers(&mut self) -> Result<Vec<Root>> {
        let mut out = Vec::new();
        let mut marker: Option<String> = None;
        loop {
            let mut q = vec![("comp".to_string(), "list".to_string())];
            if let Some(m) = &marker {
                q.push(("marker".into(), m.clone()));
            }
            let resp = common::ok(
                self.call("GET", None, "", &q, vec![], None)?,
                "list containers",
            )?;
            let doc = common::parse_xml(&common::read_text(&mut { resp })?)?;
            if let Some(cs) = doc.child("Containers") {
                for c in cs.all("Container") {
                    let Some(name) = c.text_of("Name") else {
                        continue;
                    };
                    let created = c
                        .child("Properties")
                        .and_then(|p| p.text_of("Last-Modified"))
                        .and_then(parse_http_date);
                    out.push(Root {
                        name: name.to_string(),
                        created,
                    });
                }
            }
            marker = doc
                .text_of("NextMarker")
                .map(str::to_string)
                .filter(|m| !m.is_empty());
            if marker.is_none() {
                return Ok(out);
            }
        }
    }
}

/// A client-credentials token for Azure Storage, and its expiry.
fn principal_token(
    agent: &ureq::Agent,
    tenant: &str,
    client_id: &str,
    secret: &str,
) -> Result<(String, i64)> {
    let url = format!(
        "https://login.microsoftonline.com/{}/oauth2/v2.0/token",
        encode(tenant, false)
    );
    let form = query_string(&[
        ("client_id".into(), client_id.into()),
        ("client_secret".into(), secret.into()),
        ("scope".into(), format!("{RESOURCE}/.default")),
        ("grant_type".into(), "client_credentials".into()),
    ]);
    let headers = [(
        "content-type".to_string(),
        "application/x-www-form-urlencoded".to_string(),
    )];
    let mut resp = common::send(agent, "POST", &url, &headers, Some(form.into_bytes()))?;
    let status = resp.status();
    let text = common::read_text(&mut resp)?;
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    if !status.is_success() {
        let msg = json["error_description"]
            .as_str()
            .or(json["error"].as_str())
            .unwrap_or("no detail");
        let msg = format!("the service principal sign-in failed: {msg}");
        return Err(if status.is_client_error() {
            StoreError::Denied(msg)
        } else {
            StoreError::Other(msg)
        });
    }
    let token = json["access_token"]
        .as_str()
        .ok_or_else(|| StoreError::Other("the token answer has no access_token".into()))?;
    let ttl = json["expires_in"]
        .as_i64()
        .or_else(|| json["expires_in"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(300);
    Ok((token.to_string(), common::now() + ttl))
}

/// A token from the Azure CLI's signed-in account, and its expiry.
fn cli_token() -> Result<(String, i64)> {
    let mut cmd = std::process::Command::new(if cfg!(windows) { "az.cmd" } else { "az" });
    cmd.args([
        "account",
        "get-access-token",
        "--resource",
        RESOURCE,
        "--output",
        "json",
    ]);
    cmd.stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| StoreError::Config(format!("cannot run the Azure CLI (az): {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(StoreError::Denied(format!(
            "the Azure CLI gave no token (run az login): {}",
            err.trim()
        )));
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| StoreError::Other(format!("the Azure CLI answered bad JSON: {e}")))?;
    let token = json["accessToken"]
        .as_str()
        .ok_or_else(|| StoreError::Other("the Azure CLI answer has no accessToken".into()))?;
    // `expires_on` (Unix seconds) is in az 2.54 and later. Older versions give only a local time:
    // the cache then keeps the token five minutes.
    let exp = json["expires_on"]
        .as_i64()
        .or_else(|| json["expires_on"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| common::now() + 300);
    Ok((token.to_string(), exp))
}

fn last(key: &str) -> String {
    let k = key.trim_end_matches('/');
    k.rsplit('/').next().unwrap_or(k).to_string()
}

fn blob_key(at: &ObjRef) -> Result<&str> {
    if at.key.is_empty() {
        return Err(StoreError::Config("a blob needs a name".into()));
    }
    Ok(&at.key)
}

impl ObjectStore for Azure {
    fn ping(&mut self) -> Result<()> {
        match self.container.clone() {
            Some(c) => {
                let q = [
                    ("restype".to_string(), "container".to_string()),
                    ("comp".into(), "list".into()),
                    ("maxresults".into(), "1".into()),
                ];
                let mut resp = common::ok(self.call("GET", Some(&c), "", &q, vec![], None)?, &c)?;
                common::read_text(&mut resp).map(|_| ())
            }
            None => self.list_containers().map(|_| ()),
        }
    }

    fn roots(&mut self) -> Result<Vec<Root>> {
        match &self.container {
            Some(c) => Ok(vec![Root {
                name: c.clone(),
                created: None,
            }]),
            None => self.list_containers(),
        }
    }

    fn list(&mut self, root: &str, prefix: &str, cursor: Option<&str>) -> Result<Listing> {
        let mut q = vec![
            ("restype".to_string(), "container".to_string()),
            ("comp".into(), "list".into()),
            ("delimiter".into(), "/".into()),
            ("include".into(), "metadata".into()),
            ("maxresults".into(), "1000".into()),
        ];
        if !prefix.is_empty() {
            q.push(("prefix".into(), prefix.into()));
        }
        if let Some(c) = cursor {
            q.push(("marker".into(), c.into()));
        }
        let resp = common::ok(self.call("GET", Some(root), "", &q, vec![], None)?, root)?;
        let doc = common::parse_xml(&common::read_text(&mut { resp })?)?;
        let mut entries = Vec::new();
        let mut dirs = BTreeSet::new();
        if let Some(blobs) = doc.child("Blobs") {
            for p in blobs.all("BlobPrefix") {
                if let Some(key) = p.text_of("Name") {
                    dirs.insert(key.to_string());
                    entries.push(Entry {
                        name: last(key),
                        key: key.into(),
                        kind: EntryKind::Dir,
                        size: None,
                        modified: None,
                    });
                }
            }
            for b in blobs.all("Blob") {
                let Some(name) = b.text_of("Name") else {
                    continue;
                };
                if name == prefix {
                    continue;
                }
                let props = b.child("Properties");
                let modified = props
                    .and_then(|p| p.text_of("Last-Modified"))
                    .and_then(parse_http_date);
                // An ADLS Gen2 directory is a blob with `hdi_isfolder`; show it once, as a folder.
                let folder = b
                    .child("Metadata")
                    .and_then(|m| m.text_of("hdi_isfolder"))
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                if folder || name.ends_with('/') {
                    let key = format!("{}/", name.trim_end_matches('/'));
                    if dirs.insert(key.clone()) {
                        entries.push(Entry {
                            name: last(&key),
                            key,
                            kind: EntryKind::Dir,
                            size: None,
                            modified,
                        });
                    }
                    continue;
                }
                entries.push(Entry {
                    name: last(name),
                    key: name.into(),
                    kind: EntryKind::Object,
                    size: props
                        .and_then(|p| p.text_of("Content-Length"))
                        .and_then(|s| s.trim().parse().ok()),
                    modified,
                });
            }
        }
        let cursor = doc
            .text_of("NextMarker")
            .map(str::to_string)
            .filter(|m| !m.is_empty());
        Ok(Listing { entries, cursor })
    }

    fn stat(&mut self, at: &ObjRef) -> Result<ObjMeta> {
        let key = blob_key(at)?;
        let resp = common::ok(
            self.call("HEAD", Some(&at.root), key, &[], vec![], None)?,
            key,
        )?;
        let h = |n: &str| common::header(&resp, n);
        let mut extra = Vec::new();
        for (name, label) in [
            ("x-ms-blob-type", "Blob type"),
            ("x-ms-access-tier", "Access tier"),
            ("x-ms-lease-state", "Lease"),
            ("x-ms-server-encrypted", "Encrypted"),
            ("x-ms-copy-status", "Copy status"),
            ("x-ms-copy-progress", "Copy progress"),
        ] {
            if let Some(v) = h(name) {
                extra.push((label.to_string(), v));
            }
        }
        Ok(ObjMeta {
            size: h("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            modified: h("last-modified").as_deref().and_then(parse_http_date),
            etag: h("etag").map(|e| e.trim_matches('"').to_string()),
            content_type: h("content-type"),
            extra,
        })
    }

    fn read(
        &mut self,
        at: &ObjRef,
        range: Option<Range<u64>>,
        sink: &mut dyn Write,
    ) -> Result<u64> {
        let key = blob_key(at)?;
        let mut headers = vec![];
        if let Some(r) = &range {
            if r.start >= r.end {
                return Ok(0);
            }
            headers.push(("x-ms-range".to_string(), common::range_header(r)));
        }
        let mut resp = common::ok(
            self.call("GET", Some(&at.root), key, &[], headers, None)?,
            key,
        )?;
        common::drain(&mut resp, sink)
    }

    fn write(
        &mut self,
        at: &ObjRef,
        src: &mut dyn Read,
        _len: Option<u64>,
        meta: &PutMeta,
    ) -> Result<()> {
        let key = blob_key(at)?.to_string();
        let body = common::slurp(src)?;
        let mut headers = vec![("x-ms-blob-type".to_string(), "BlockBlob".to_string())];
        if let Some(ct) = &meta.content_type {
            headers.push(("content-type".into(), ct.clone()));
        }
        let mut resp = common::ok(
            self.call("PUT", Some(&at.root), &key, &[], headers, Some(body))?,
            &key,
        )?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn delete(&mut self, at: &ObjRef) -> Result<()> {
        let key = blob_key(at)?.to_string();
        let resp = self.call("DELETE", Some(&at.root), &key, &[], vec![], None)?;
        // An ADLS Gen2 directory is the blob without the trailing `/`.
        if resp.status().as_u16() == 404 && key.ends_with('/') {
            let dir = key.trim_end_matches('/').to_string();
            let mut resp = common::ok(
                self.call("DELETE", Some(&at.root), &dir, &[], vec![], None)?,
                &key,
            )?;
            return common::read_text(&mut resp).map(|_| ());
        }
        let mut resp = common::ok(resp, &key)?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn copy(&mut self, from: &ObjRef, to: &ObjRef) -> Result<()> {
        let (src, dst) = (blob_key(from)?.to_string(), blob_key(to)?.to_string());
        if src.ends_with('/') {
            return Err(StoreError::Unsupported("copy a folder blob by blob".into()));
        }
        let source = self.url(&self.path(Some(&from.root), &src), &[]);
        let headers = vec![("x-ms-copy-source".to_string(), source)];
        // The copy can stay pending after 202: `stat` reports its status in `extra`.
        let mut resp = common::ok(
            self.call("PUT", Some(&to.root), &dst, &[], headers, Some(Vec::new()))?,
            &dst,
        )?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn mkdir(&mut self, at: &ObjRef) -> Result<()> {
        let dir = at.key.trim_end_matches('/').to_string();
        if dir.is_empty() {
            return Err(StoreError::Config("a folder needs a name".into()));
        }
        let headers = vec![("x-ms-blob-type".to_string(), "BlockBlob".to_string())];
        let marker = format!("{dir}/");
        let resp = self.call(
            "PUT",
            Some(&at.root),
            &marker,
            &[],
            headers.clone(),
            Some(Vec::new()),
        )?;
        let status = resp.status().as_u16();
        if (400..500).contains(&status) && !matches!(status, 401 | 403 | 404) {
            // A hierarchical-namespace account refuses a name with a trailing `/`: make a real
            // directory instead.
            let mut headers = headers;
            headers.push(("x-ms-meta-hdi_isfolder".into(), "true".into()));
            let mut resp = common::ok(
                self.call("PUT", Some(&at.root), &dir, &[], headers, Some(Vec::new()))?,
                &dir,
            )?;
            return common::read_text(&mut resp).map(|_| ());
        }
        let mut resp = common::ok(resp, &marker)?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn presign(&mut self, at: &ObjRef, ttl: Duration) -> Result<Option<String>> {
        let key = blob_key(at)?;
        let path = self.path(Some(&at.root), key);
        let base = format!("{}://{}{path}", self.base.scheme, self.base.host);
        match &self.auth {
            Auth::Key(k) => {
                let exp = common::now() + ttl.as_secs().max(1) as i64;
                let sas = service_sas(
                    &self.account,
                    k,
                    &at.root,
                    key,
                    exp,
                    self.base.scheme == "http",
                );
                Ok(Some(format!("{base}?{sas}")))
            }
            Auth::Sas(sas) => Ok(Some(format!("{base}?{sas}"))),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cred::SecretParts;

    struct Never;
    impl TokenSource for Never {
        fn token(&self) -> Result<String> {
            panic!("a refused endpoint must never ask for a token")
        }
    }

    #[test]
    fn a_token_goes_only_to_an_azure_storage_endpoint() {
        assert!(takes_token("acct.blob.core.windows.net"));
        assert!(takes_token("ACCT.blob.core.chinacloudapi.cn:443"));
        assert!(takes_token("acct.z12.blob.storage.azure.net"));
        assert!(!takes_token("blob.core.windows.net"), "no account label");
        assert!(!takes_token("acct.blob.core.windows.net.evil.example"));
        assert!(!takes_token("evilblob.core.windows.net"));
        assert!(!takes_token("127.0.0.1:10000"));

        let params = |pairs: &[(&str, &str)]| -> Params {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        // A shared file that points the suffix at another host: refused before any request.
        let evil = params(&[("account", "acct"), ("endpoint_suffix", "evil.example")]);
        for cred in [Credential::Bearer(Box::new(Never)), Credential::Ambient] {
            let error = connect(&evil, cred).err().expect("refused");
            assert!(error.to_string().contains("not an Azure Storage endpoint"));
        }
        let mut sp = SecretParts::new();
        for k in ["tenant_id", "client_id", "client_secret"] {
            sp.insert(k.into(), "x".into());
        }
        assert!(connect(&evil, Credential::Secret(sp)).is_err());
        // A key signs and sends no token: any endpoint (Azurite, a proxy) is fine.
        let mut key = SecretParts::new();
        key.insert("account_key".into(), "a2V5PT0=".into());
        assert!(connect(&evil, Credential::Secret(key)).is_ok());
        // The public cloud, the default suffix: accepted (no request at connect).
        let good = params(&[("account", "acct")]);
        assert!(connect(&good, Credential::Bearer(Box::new(Never))).is_ok());
    }

    #[test]
    fn shared_key_string_layout() {
        let headers = vec![
            ("x-ms-version".to_string(), VERSION.to_string()),
            ("x-ms-date".into(), "Fri, 24 May 2013 00:00:00 GMT".into()),
            ("Content-Type".into(), "text/plain".into()),
            ("x-ms-blob-type".into(), "BlockBlob".into()),
        ];
        let q = vec![
            ("restype".to_string(), "container".to_string()),
            ("comp".into(), "list".into()),
        ];
        let s = shared_key_string("PUT", "acct", "/c/a%20b.txt", &q, &headers, 5);
        assert_eq!(
            s,
            "PUT\n\n\n5\n\ntext/plain\n\n\n\n\n\n\n\
             x-ms-blob-type:BlockBlob\n\
             x-ms-date:Fri, 24 May 2013 00:00:00 GMT\n\
             x-ms-version:2023-11-03\n\
             /acct/c/a%20b.txt\ncomp:list\nrestype:container"
        );
        // A zero length is an empty line, not `0`.
        let s = shared_key_string("GET", "acct", "/", &[], &[], 0);
        assert_eq!(s, "GET\n\n\n\n\n\n\n\n\n\n\n\n/acct/");
    }

    #[test]
    fn connection_string() {
        let cs = ConnString::parse(
            "DefaultEndpointsProtocol=https;AccountName=acct;AccountKey=a2V5PT0=;EndpointSuffix=core.chinacloudapi.cn",
        );
        assert_eq!(cs.account.as_deref(), Some("acct"));
        assert_eq!(cs.key.as_deref(), Some("a2V5PT0="));
        assert_eq!(cs.suffix.as_deref(), Some("core.chinacloudapi.cn"));
        let cs = ConnString::parse(
            "BlobEndpoint=https://a.blob.core.windows.net/;SharedAccessSignature=sv=2022&sig=x%2F",
        );
        assert_eq!(cs.sas.as_deref(), Some("sv=2022&sig=x%2F"));
        assert_eq!(
            cs.blob_endpoint.as_deref(),
            Some("https://a.blob.core.windows.net/")
        );
    }

    #[test]
    fn sas_has_the_signed_fields() {
        let sas = service_sas("acct", b"key", "c", "a.txt", 1_369_353_600, false);
        let pairs = query_pairs(&sas);
        let get = |k: &str| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("sv"), Some(VERSION));
        assert_eq!(get("sr"), Some("b"));
        assert_eq!(get("sp"), Some("r"));
        assert_eq!(get("se"), Some("2013-05-24T00:00:00Z"));
        let fields = [
            "r",
            "",
            "2013-05-24T00:00:00Z",
            "/blob/acct/c/a.txt",
            "",
            "",
            "https",
            VERSION,
            "b",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ];
        assert_eq!(
            get("sig"),
            Some(
                STANDARD
                    .encode(hmac256(b"key", fields.join("\n").as_bytes()))
                    .as_str()
            )
        );
    }

    #[test]
    fn paths() {
        let a = Azure {
            agent: common::agent(),
            account: "acct".into(),
            base: Endpoint::parse("https://acct.blob.core.windows.net").unwrap(),
            container: None,
            auth: Auth::Sas("sv=1&sig=x".into()),
        };
        assert_eq!(a.path(None, ""), "/");
        assert_eq!(a.path(Some("c"), ""), "/c");
        assert_eq!(a.path(Some("c"), "d/e f"), "/c/d/e%20f");
        assert_eq!(
            a.url("/c", &[("comp".into(), "list".into())]),
            "https://acct.blob.core.windows.net/c?comp=list&sv=1&sig=x"
        );
    }
}
