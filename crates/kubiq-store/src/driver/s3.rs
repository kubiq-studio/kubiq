//! `kubiq.s3`: Amazon S3 and the S3-compatible servers (MinIO, R2, Ceph), over REST with SigV4.

use std::io::{Read, Write};
use std::ops::Range;
use std::time::Duration;

use super::common::{
    self, Endpoint, Resp, encode, flag, hex, hmac256, iso_basic, param, parse_http_date, parse_iso,
    sha256_hex,
};
use crate::cred::Credential;
use crate::model::{
    Entry, EntryKind, Listing, ObjMeta, ObjRef, ObjectStore, PutMeta, Result, Root, StoreError,
};
use crate::spec::{
    AuthKind, AuthOption, Caps, DriverSpec, FieldKind, FieldSpec, Params, SecretPart,
};

pub const ID: &str = "kubiq.s3";

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The longest TTL SigV4 allows on a presigned URL: seven days.
const PRESIGN_MAX: u64 = 604_800;

pub fn spec() -> DriverSpec {
    let f =
        |key: &str, label: &str, kind: FieldKind, default: Option<&str>, help: &str| FieldSpec {
            key: key.into(),
            label: label.into(),
            kind,
            required: false,
            default: default.map(str::to_string),
            help: Some(help.into()),
        };
    let part = |key: &str, label: &str, masked: bool| SecretPart {
        key: key.into(),
        label: label.into(),
        masked,
    };
    DriverSpec {
        id: ID.into(),
        label: "Amazon S3 and compatible".into(),
        caps: Caps {
            write: true,
            server_copy: true,
            presign: true,
            real_dirs: false,
            many_roots: true,
        },
        fields: vec![
            f(
                "region",
                "Region",
                FieldKind::Text,
                Some("us-east-1"),
                "The bucket's region. MinIO accepts any value.",
            ),
            f(
                "endpoint",
                "Endpoint",
                FieldKind::Url,
                None,
                "Leave empty for AWS. Set it for MinIO, R2 or Ceph.",
            ),
            f(
                "path_style",
                "Path-style addressing",
                FieldKind::Bool,
                Some("false"),
                "Most S3-compatible servers need this.",
            ),
            f(
                "bucket",
                "Bucket",
                FieldKind::Text,
                None,
                "Show only this bucket. Set it when the credential cannot list buckets.",
            ),
            f(
                "profile",
                "AWS profile",
                FieldKind::Text,
                None,
                "For the default chain. Empty: AWS_PROFILE, then default.",
            ),
        ],
        auth: vec![
            AuthOption {
                id: "keys".into(),
                label: "Access key".into(),
                kind: AuthKind::Secret {
                    parts: vec![
                        part("access_key_id", "Access key ID", false),
                        part("secret_access_key", "Secret access key", true),
                        part("session_token", "Session token (optional)", true),
                    ],
                },
            },
            AuthOption {
                id: "ambient".into(),
                label: "AWS default chain".into(),
                kind: AuthKind::Ambient {
                    chain: "AWS environment variables, then ~/.aws/credentials".into(),
                },
            },
            AuthOption {
                id: "none".into(),
                label: "Anonymous (public bucket)".into(),
                kind: AuthKind::None,
            },
        ],
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Keys {
    pub id: String,
    pub secret: String,
    pub token: Option<String>,
}

pub struct S3 {
    agent: ureq::Agent,
    region: String,
    endpoint: Option<Endpoint>,
    path_style: bool,
    bucket: Option<String>,
    keys: Option<Keys>,
}

pub fn connect(params: &Params, cred: Credential) -> Result<Box<dyn ObjectStore>> {
    let endpoint = param(params, "endpoint").map(Endpoint::parse).transpose()?;
    let keys = match cred {
        Credential::None => None,
        Credential::Secret(parts) => {
            let get = |k: &str| {
                parts
                    .get(k)
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            };
            Some(Keys {
                id: get("access_key_id")
                    .ok_or_else(|| StoreError::Config("the access key ID is empty".into()))?,
                secret: get("secret_access_key")
                    .ok_or_else(|| StoreError::Config("the secret access key is empty".into()))?,
                token: get("session_token"),
            })
        }
        Credential::Ambient => Some(ambient(param(params, "profile"))?),
        other => return Err(StoreError::Config(format!("S3 does not take {other:?}"))),
    };
    Ok(Box::new(S3 {
        agent: common::agent(),
        region: param(params, "region").unwrap_or("us-east-1").to_string(),
        endpoint,
        path_style: flag(params, "path_style"),
        bucket: param(params, "bucket").map(str::to_string),
        keys,
    }))
}

/// The AWS default chain, the part Kubiq reads: the environment, then the shared credentials file.
fn ambient(profile: Option<&str>) -> Result<Keys> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    if let (Some(id), Some(secret)) = (env("AWS_ACCESS_KEY_ID"), env("AWS_SECRET_ACCESS_KEY")) {
        return Ok(Keys {
            id,
            secret,
            token: env("AWS_SESSION_TOKEN"),
        });
    }
    let profile = profile
        .map(str::to_string)
        .or_else(|| env("AWS_PROFILE"))
        .unwrap_or_else(|| "default".into());
    let path = env("AWS_SHARED_CREDENTIALS_FILE")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            let home = env("HOME").or_else(|| env("USERPROFILE"))?;
            Some(std::path::Path::new(&home).join(".aws").join("credentials"))
        });
    let text = path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    profile_keys(&text, &profile).ok_or_else(|| {
        StoreError::Config(format!(
            "no AWS credentials: AWS_ACCESS_KEY_ID is not set, and ~/.aws/credentials has no profile {profile}"
        ))
    })
}

/// The keys of one `[profile]` section of an INI credentials file.
fn profile_keys(text: &str, profile: &str) -> Option<Keys> {
    let mut inside = false;
    let (mut id, mut secret, mut token) = (None, None, None);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.trim() == profile;
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let v = Some(v.trim().to_string());
            match k.trim() {
                "aws_access_key_id" => id = v,
                "aws_secret_access_key" => secret = v,
                "aws_session_token" => token = v,
                _ => {}
            }
        }
    }
    Some(Keys {
        id: id?,
        secret: secret?,
        token,
    })
}

// --- SigV4 ---

fn signing_key(secret: &str, date: &str, region: &str) -> [u8; 32] {
    let k = hmac256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k = hmac256(&k, region.as_bytes());
    let k = hmac256(&k, b"s3");
    hmac256(&k, b"aws4_request")
}

/// The canonical query: pairs encoded, then sorted.
fn canonical_query(pairs: &[(String, String)]) -> String {
    let mut enc: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (encode(k, false), encode(v, false)))
        .collect();
    enc.sort();
    enc.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// The signature of a canonical request. `headers` holds lowercase names, `host` included.
#[allow(clippy::too_many_arguments)]
fn signature(
    keys: &Keys,
    region: &str,
    amz_date: &str,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    payload: &str,
) -> (String, String) {
    let mut h: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    h.sort();
    let canon_headers: String = h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed = h
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let creq = format!("{method}\n{path}\n{query}\n{canon_headers}\n{signed}\n{payload}");
    let date = &amz_date[..8];
    let scope = format!("{date}/{region}/s3/aws4_request");
    let sts = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(creq.as_bytes())
    );
    let sig = hex(&hmac256(
        &signing_key(&keys.secret, date, region),
        sts.as_bytes(),
    ));
    (sig, signed)
}

/// The `Authorization` header value.
#[allow(clippy::too_many_arguments)]
fn authorization(
    keys: &Keys,
    region: &str,
    amz_date: &str,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    payload: &str,
) -> String {
    let (sig, signed) = signature(
        keys, region, amz_date, method, path, query, headers, payload,
    );
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{}/{region}/s3/aws4_request, SignedHeaders={signed}, Signature={sig}",
        keys.id,
        &amz_date[..8]
    )
}

/// A presigned GET URL, signed in the query.
fn presign_url(
    keys: &Keys,
    region: &str,
    scheme: &str,
    host: &str,
    path: &str,
    at: i64,
    ttl: u64,
) -> String {
    let amz_date = iso_basic(at);
    let mut q = vec![
        (
            "X-Amz-Algorithm".to_string(),
            "AWS4-HMAC-SHA256".to_string(),
        ),
        (
            "X-Amz-Credential".into(),
            format!("{}/{}/{region}/s3/aws4_request", keys.id, &amz_date[..8]),
        ),
        ("X-Amz-Date".into(), amz_date.clone()),
        ("X-Amz-Expires".into(), ttl.to_string()),
        ("X-Amz-SignedHeaders".into(), "host".into()),
    ];
    if let Some(t) = &keys.token {
        q.push(("X-Amz-Security-Token".into(), t.clone()));
    }
    let query = canonical_query(&q);
    let headers = [("host".to_string(), host.to_string())];
    let (sig, _) = signature(
        keys,
        region,
        &amz_date,
        "GET",
        path,
        &query,
        &headers,
        "UNSIGNED-PAYLOAD",
    );
    format!("{scheme}://{host}{path}?{query}&X-Amz-Signature={sig}")
}

// --- the driver ---

impl S3 {
    /// Scheme, host and encoded path of a bucket and key; no bucket is the service itself.
    fn target(&self, bucket: Option<&str>, key: &str) -> (String, String, String) {
        let key = encode(key, true);
        let (scheme, host, base, path_style) = match &self.endpoint {
            None => (
                "https".to_string(),
                format!("s3.{}.amazonaws.com", self.region),
                String::new(),
                self.path_style || bucket.is_some_and(|b| b.contains('.')),
            ),
            Some(e) => (
                e.scheme.clone(),
                e.host.clone(),
                e.path.clone(),
                self.path_style,
            ),
        };
        match bucket {
            None => (scheme, host, format!("{base}/")),
            Some(b) if path_style => (scheme, host, format!("{base}/{}/{key}", encode(b, false))),
            Some(b) => (scheme, format!("{b}.{host}"), format!("{base}/{key}")),
        }
    }

    fn call(
        &self,
        method: &str,
        bucket: Option<&str>,
        key: &str,
        query: &[(String, String)],
        mut headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) -> Result<Resp> {
        let (scheme, host, path) = self.target(bucket, key);
        let query = canonical_query(query);
        let url = if query.is_empty() {
            format!("{scheme}://{host}{path}")
        } else {
            format!("{scheme}://{host}{path}?{query}")
        };
        if let Some(keys) = &self.keys {
            let payload = body
                .as_deref()
                .map(sha256_hex)
                .unwrap_or_else(|| EMPTY_SHA256.to_string());
            let amz_date = iso_basic(common::now());
            headers.push(("x-amz-date".into(), amz_date.clone()));
            headers.push(("x-amz-content-sha256".into(), payload.clone()));
            if let Some(t) = &keys.token {
                headers.push(("x-amz-security-token".into(), t.clone()));
            }
            let mut signed = headers.clone();
            signed.push(("host".into(), host.clone()));
            let auth = authorization(
                keys,
                &self.region,
                &amz_date,
                method,
                &path,
                &query,
                &signed,
                &payload,
            );
            headers.push(("authorization".into(), auth));
        }
        let mut resp = common::send(&self.agent, method, &url, &headers, body)?;
        if resp.status().is_redirection()
            && let Some(region) = common::header(&resp, "x-amz-bucket-region")
        {
            let _ = common::read_text(&mut resp);
            return Err(StoreError::Config(format!(
                "the bucket is in region {region}: set the region field to {region}"
            )));
        }
        Ok(resp)
    }

    fn list_buckets(&self) -> Result<Vec<Root>> {
        let resp = common::ok(
            self.call("GET", None, "", &[], vec![], None)?,
            "list buckets",
        )?;
        let doc = common::parse_xml(&common::read_text(&mut { resp })?)?;
        let Some(buckets) = doc.child("Buckets") else {
            return Ok(vec![]);
        };
        Ok(buckets
            .all("Bucket")
            .filter_map(|b| {
                Some(Root {
                    name: b.text_of("Name")?.to_string(),
                    created: b.text_of("CreationDate").and_then(parse_iso),
                })
            })
            .collect())
    }
}

/// The last segment of a key, without the trailing `/`.
fn last(key: &str) -> String {
    let k = key.trim_end_matches('/');
    k.rsplit('/').next().unwrap_or(k).to_string()
}

fn object_key(at: &ObjRef) -> Result<&str> {
    if at.key.is_empty() {
        return Err(StoreError::Config("an object needs a key".into()));
    }
    Ok(&at.key)
}

impl ObjectStore for S3 {
    fn ping(&mut self) -> Result<()> {
        match self.bucket.clone() {
            Some(b) => {
                let q = [
                    ("list-type".to_string(), "2".to_string()),
                    ("max-keys".into(), "1".into()),
                ];
                let mut resp = common::ok(self.call("GET", Some(&b), "", &q, vec![], None)?, &b)?;
                common::read_text(&mut resp).map(|_| ())
            }
            None => self.list_buckets().map(|_| ()),
        }
    }

    fn roots(&mut self) -> Result<Vec<Root>> {
        match &self.bucket {
            Some(b) => Ok(vec![Root {
                name: b.clone(),
                created: None,
            }]),
            None => self.list_buckets(),
        }
    }

    fn list(&mut self, root: &str, prefix: &str, cursor: Option<&str>) -> Result<Listing> {
        let mut q = vec![
            ("list-type".to_string(), "2".to_string()),
            ("delimiter".into(), "/".into()),
            ("max-keys".into(), "1000".into()),
        ];
        if !prefix.is_empty() {
            q.push(("prefix".into(), prefix.into()));
        }
        if let Some(c) = cursor {
            q.push(("continuation-token".into(), c.into()));
        }
        let resp = common::ok(self.call("GET", Some(root), "", &q, vec![], None)?, root)?;
        let doc = common::parse_xml(&common::read_text(&mut { resp })?)?;
        let mut entries = Vec::new();
        for p in doc.all("CommonPrefixes") {
            if let Some(key) = p.text_of("Prefix") {
                entries.push(Entry {
                    name: last(key),
                    key: key.into(),
                    kind: EntryKind::Dir,
                    size: None,
                    modified: None,
                });
            }
        }
        for c in doc.all("Contents") {
            let Some(key) = c.text_of("Key") else {
                continue;
            };
            if key == prefix {
                continue;
            }
            entries.push(Entry {
                name: last(key),
                key: key.into(),
                kind: if key.ends_with('/') {
                    EntryKind::Dir
                } else {
                    EntryKind::Object
                },
                size: c.text_of("Size").and_then(|s| s.trim().parse().ok()),
                modified: c.text_of("LastModified").and_then(parse_iso),
            });
        }
        let truncated = doc
            .text_of("IsTruncated")
            .is_some_and(|t| t.trim() == "true");
        let cursor = doc
            .text_of("NextContinuationToken")
            .map(str::to_string)
            .filter(|t| truncated && !t.is_empty());
        Ok(Listing { entries, cursor })
    }

    fn stat(&mut self, at: &ObjRef) -> Result<ObjMeta> {
        let key = object_key(at)?;
        let resp = common::ok(
            self.call("HEAD", Some(&at.root), key, &[], vec![], None)?,
            key,
        )?;
        let h = |n: &str| common::header(&resp, n);
        let mut extra = Vec::new();
        for (name, label) in [
            ("x-amz-storage-class", "Storage class"),
            ("x-amz-server-side-encryption", "Encryption"),
            ("x-amz-version-id", "Version"),
            ("cache-control", "Cache-Control"),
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
        let key = object_key(at)?;
        let mut headers = vec![];
        if let Some(r) = &range {
            if r.start >= r.end {
                return Ok(0);
            }
            headers.push(("range".to_string(), common::range_header(r)));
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
        let key = object_key(at)?;
        let body = common::slurp(src)?;
        let mut headers = vec![];
        if let Some(ct) = &meta.content_type {
            headers.push(("content-type".to_string(), ct.clone()));
        }
        let mut resp = common::ok(
            self.call("PUT", Some(&at.root), key, &[], headers, Some(body))?,
            key,
        )?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn delete(&mut self, at: &ObjRef) -> Result<()> {
        let key = object_key(at)?;
        let mut resp = common::ok(
            self.call("DELETE", Some(&at.root), key, &[], vec![], None)?,
            key,
        )?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn copy(&mut self, from: &ObjRef, to: &ObjRef) -> Result<()> {
        let (src, dst) = (object_key(from)?, object_key(to)?);
        if src.ends_with('/') {
            return Err(StoreError::Unsupported(
                "copy a folder object by object".into(),
            ));
        }
        let source = format!("/{}/{}", encode(&from.root, false), encode(src, true));
        let headers = vec![("x-amz-copy-source".to_string(), source)];
        let resp = common::ok(
            self.call("PUT", Some(&to.root), dst, &[], headers, Some(Vec::new()))?,
            dst,
        )?;
        // CopyObject can answer 200 with an error in the body.
        let body = common::read_text(&mut { resp })?;
        if let (Some(code), msg) = common::error_text(&body) {
            return Err(StoreError::Other(format!(
                "{dst}: {code}: {}",
                msg.unwrap_or_default()
            )));
        }
        Ok(())
    }

    fn mkdir(&mut self, at: &ObjRef) -> Result<()> {
        let key = if at.key.ends_with('/') {
            at.key.clone()
        } else {
            format!("{}/", at.key)
        };
        if key == "/" {
            return Err(StoreError::Config("a folder needs a name".into()));
        }
        let mut resp = common::ok(
            self.call("PUT", Some(&at.root), &key, &[], vec![], Some(Vec::new()))?,
            &key,
        )?;
        common::read_text(&mut resp).map(|_| ())
    }

    fn presign(&mut self, at: &ObjRef, ttl: Duration) -> Result<Option<String>> {
        let Some(keys) = &self.keys else {
            return Ok(None);
        };
        let key = object_key(at)?;
        let (scheme, host, path) = self.target(Some(&at.root), key);
        let ttl = ttl.as_secs().clamp(1, PRESIGN_MAX);
        Ok(Some(presign_url(
            keys,
            &self.region,
            &scheme,
            &host,
            &path,
            common::now(),
            ttl,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Keys {
        Keys {
            id: "AKIAIOSFODNN7EXAMPLE".into(),
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            token: None,
        }
    }

    /// The "GET Object" example of the AWS SigV4 header-signing documentation.
    #[test]
    fn sigv4_header_vector() {
        let headers = vec![
            (
                "host".to_string(),
                "examplebucket.s3.amazonaws.com".to_string(),
            ),
            ("range".into(), "bytes=0-9".into()),
            ("x-amz-content-sha256".into(), EMPTY_SHA256.into()),
            ("x-amz-date".into(), "20130524T000000Z".into()),
        ];
        let auth = authorization(
            &example(),
            "us-east-1",
            "20130524T000000Z",
            "GET",
            "/test.txt",
            "",
            &headers,
            EMPTY_SHA256,
        );
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    /// The "GET Bucket (List Objects)" example: a query string in the canonical request.
    #[test]
    fn sigv4_query_vector() {
        let headers = vec![
            (
                "host".to_string(),
                "examplebucket.s3.amazonaws.com".to_string(),
            ),
            ("x-amz-content-sha256".into(), EMPTY_SHA256.into()),
            ("x-amz-date".into(), "20130524T000000Z".into()),
        ];
        let q = canonical_query(&[
            ("prefix".into(), "J".into()),
            ("max-keys".into(), "2".into()),
        ]);
        assert_eq!(q, "max-keys=2&prefix=J");
        let (sig, _) = signature(
            &example(),
            "us-east-1",
            "20130524T000000Z",
            "GET",
            "/",
            &q,
            &headers,
            EMPTY_SHA256,
        );
        assert_eq!(
            sig,
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
        );
    }

    /// The presigned-URL example of the AWS SigV4 query-signing documentation.
    #[test]
    fn sigv4_presign_vector() {
        let at = common::parse_iso("2013-05-24T00:00:00Z").unwrap();
        let url = presign_url(
            &example(),
            "us-east-1",
            "https",
            "examplebucket.s3.amazonaws.com",
            "/test.txt",
            at,
            86_400,
        );
        assert_eq!(
            url,
            "https://examplebucket.s3.amazonaws.com/test.txt?X-Amz-Algorithm=AWS4-HMAC-SHA256\
             &X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request\
             &X-Amz-Date=20130524T000000Z&X-Amz-Expires=86400&X-Amz-SignedHeaders=host\
             &X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        );
    }

    #[test]
    fn addressing() {
        let mut s = S3 {
            agent: common::agent(),
            region: "eu-west-1".into(),
            endpoint: None,
            path_style: false,
            bucket: None,
            keys: None,
        };
        assert_eq!(
            s.target(Some("b"), "a b/c"),
            (
                "https".into(),
                "b.s3.eu-west-1.amazonaws.com".into(),
                "/a%20b/c".into()
            )
        );
        assert_eq!(s.target(Some("my.b"), "k").2, "/my.b/k");
        assert_eq!(s.target(None, "").1, "s3.eu-west-1.amazonaws.com");
        s.endpoint = Some(Endpoint::parse("http://127.0.0.1:9000").unwrap());
        s.path_style = true;
        assert_eq!(
            s.target(Some("b"), "k"),
            ("http".into(), "127.0.0.1:9000".into(), "/b/k".into())
        );
    }

    #[test]
    fn credentials_file() {
        let text = "[default]\naws_access_key_id = A\naws_secret_access_key = B\n\n[work]\naws_access_key_id=C\naws_secret_access_key=D\naws_session_token=E\n";
        let k = profile_keys(text, "work").unwrap();
        assert_eq!(
            (k.id.as_str(), k.secret.as_str(), k.token.as_deref()),
            ("C", "D", Some("E"))
        );
        assert!(profile_keys(text, "nope").is_none());
    }
}
