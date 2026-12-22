//! One send, and the two questions that share its first half: which variables a request uses, and
//! the request as a curl command.
//!
//! **The order is the rule.** The variables are resolved first. Then the origin of the **final**
//! URL is checked for each secret that went into the request. Then a protected environment asks.
//! Only after that is a body file read and the network used.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use kubiq_http::client::{ClientError, Incoming, Outgoing, Payload, Tls};
use kubiq_http::curl;
use kubiq_http::model::{Auth, PartValue, Request};
use kubiq_http::resolve::{self, PrepareError, Prepared, PreparedBody, Scope};
use kubiq_proto::api::{
    Exchange, HistoryOutcome, HistoryRow, ResponseView, SendFailure, SendSpec, SentView,
    VariableView,
};
use kubiq_proto::ids::ApiHistoryId;

use super::history::{KeptResponse, MAX_BODY, as_text};
use super::scope::{Loaded, Mask, basic};
use super::values::Values;
use super::{Ctx, Shared, collection};

/// The most that the files of one body hold together.
const MAX_BODY_FILES: u64 = 64 * 1024 * 1024;
/// The largest CA file.
const MAX_CA: u64 = 1024 * 1024;

fn load(shared: &Shared, ctx: &Ctx, spec: &SendSpec) -> Result<(Loaded, Values), String> {
    let (_, place) = shared.place(ctx, spec.file.source)?;
    // The secrets first. A new secret removes its origins before it is filed, so a value that is read
    // here never meets the origins of an older one.
    let held = shared.secrets.held(ctx.owner(), spec.file.source);
    let values = Values::load(&shared.values_file(ctx)).map_err(|error| error.to_string())?;
    let loaded = Loaded::load(ctx, &held, &values, &place.root, spec)?;
    Ok((loaded, values))
}

/// Send a request. The answer goes to the asker as it arrived, and to the history masked.
pub fn send(
    shared: &Shared,
    ctx: &Ctx,
    spec: &SendSpec,
    confirmed: bool,
    cancel: &AtomicBool,
) -> Result<Box<Exchange>, SendFailure> {
    let (loaded, values) = load(shared, ctx, spec).map_err(SendFailure::Failed)?;
    let scope = loaded.scope(&loaded.secret_values());
    let plain = loaded.mask(&scope);
    let prepared = resolve::prepare(&loaded.request, &loaded.folders, &loaded.collection, &scope)
        .map_err(|error| match error {
        PrepareError::Unresolved(names) => SendFailure::Unresolved(names),
        other => SendFailure::Failed(plain.text(&other.to_string())),
    })?;
    // Not for a question: a file writes the auth, so its text could hide the host from the person.
    let mask = plain.with_auth(&prepared);
    let failed = |why: String| SendFailure::Failed(mask.text(&why));

    if !prepared.secrets.is_empty() {
        let origin = resolve::origin(&prepared.url)
            .ok_or_else(|| failed("The URL has no host that Kubiq can check.".into()))?;
        // Filed as the person saw it: a host can hold a secret.
        let origin = loaded.origin(&origin);
        let asked: Vec<String> = prepared
            .secrets
            .iter()
            .filter(|name| {
                let holder = holder(&loaded, spec.environment.as_deref(), name);
                !values.of(spec.file.source, &holder).allows(name, &origin)
            })
            .cloned()
            .collect();
        if !asked.is_empty() {
            return Err(SendFailure::NeedsOrigin {
                origin,
                secrets: asked,
            });
        }
    }

    let reads = ["GET", "HEAD", "OPTIONS"]
        .iter()
        .any(|method| prepared.method.eq_ignore_ascii_case(method));
    if loaded.marks.protected && !reads && !confirmed {
        return Err(SendFailure::NeedsConfirm {
            method: prepared.method.clone(),
            url: plain.url(&prepared.url),
        });
    }

    let (_, place) = shared
        .place(ctx, spec.file.source)
        .map_err(SendFailure::Failed)?;
    let payload = payload(&place.root, &prepared.body).map_err(&failed)?;
    let tls = Tls {
        ca_pem: match &loaded.marks.ca_file {
            Some(file) => Some(ca(&ctx.project_path, file).map_err(&failed)?),
            None => None,
        },
        verify_off: loaded.marks.verify_off && !loaded.marks.protected,
    };
    let sent = sent(&prepared, &mask);
    let file = collection::clean(&spec.file.path)
        .map(|rel| place.root.join(rel))
        .map_err(SendFailure::Failed)?;
    let was_there = file.is_file();
    let outgoing = Outgoing {
        method: prepared.method,
        url: prepared.url,
        headers: prepared.headers,
        payload,
        secret_headers: prepared.secret_headers,
        secret_body: prepared.secret_body,
        timeout_ms: prepared.timeout_ms,
        follow_redirects: prepared.follow_redirects,
        max_redirects: prepared.max_redirects,
        tls,
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(SendFailure::Cancelled);
    }
    let at = chrono::Utc::now().timestamp_millis();
    let answer = shared.transport.send(&outgoing, cancel);
    // The tab was told already, and nobody reads this answer.
    if cancel.load(Ordering::Relaxed) || matches!(answer, Err(ClientError::Cancelled)) {
        return Err(SendFailure::Cancelled);
    }

    let answer = answer.map_err(|error| mask.text(&error.to_string()));
    let row = HistoryRow {
        id: ApiHistoryId::generate(),
        at,
        environment: spec.environment.clone(),
        example: loaded.example.clone(),
        method: sent.method.clone(),
        url: sent.url.clone(),
        outcome: match &answer {
            Ok(answer) => HistoryOutcome::Answered {
                status: answer.status,
                elapsed_ms: answer.elapsed_ms,
            },
            Err(why) => HistoryOutcome::Failed(why.clone()),
        },
    };
    let kept = answer.as_ref().ok().map(|answer| kept(answer, &mask));
    // The history of a file that was deleted during the send would go to the next file of that name.
    let gone = was_there && !file.is_file();
    if !gone
        && let Err(error) =
            shared
                .history(ctx)
                .add(spec.file.source, &spec.file.path, &row, sent.clone(), kept)
    {
        tracing::warn!("an API send was not kept in the history: {error}");
    }

    let answer = answer.map_err(SendFailure::Failed)?;
    Ok(Box::new(Exchange {
        sent,
        response: ResponseView {
            size: size(&answer),
            status: answer.status,
            status_text: answer.status_text,
            headers: answer
                .headers
                .into_iter()
                .map(|(name, value)| kubiq_proto::api::Pair::new(name, value))
                .collect(),
            body: answer.body,
            truncated: answer.truncated,
            elapsed_ms: answer.elapsed_ms,
            redirects: answer.redirects,
        },
    }))
}

/// The environment that a secret's allowed origins are filed with.
pub fn holder(loaded: &Loaded, chosen: Option<&str>, name: &str) -> String {
    loaded
        .env
        .secrets
        .get(name)
        .map(|secret| secret.holder.clone())
        .unwrap_or_else(|| chosen.unwrap_or_default().to_string())
}

/// The whole body's size. The client counts only what it kept, so a cut body's size is what the
/// server said.
fn size(answer: &Incoming) -> u64 {
    let kept = answer.body.len() as u64;
    if !answer.truncated {
        return kept;
    }
    answer
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
        .unwrap_or_default()
        .max(kept + 1)
}

/// A response as the history holds it.
fn kept(answer: &Incoming, mask: &Mask) -> KeptResponse {
    let text = as_text(&answer.body, answer.truncated);
    let (body, cut) = text
        .map(|text| mask.start(text, MAX_BODY))
        .unwrap_or_default();
    KeptResponse {
        status: answer.status,
        status_text: mask.text(&answer.status_text),
        headers: mask.pairs(&answer.headers),
        body,
        size: size(answer),
        truncated: answer.truncated || cut || text.is_none(),
        elapsed_ms: answer.elapsed_ms,
        redirects: answer.redirects.iter().map(|url| mask.url(url)).collect(),
    }
}

/// The request as it leaves, masked. A body file is its path.
fn sent(prepared: &Prepared, mask: &Mask) -> SentView {
    let body = match &prepared.body {
        PreparedBody::Empty => String::new(),
        PreparedBody::Text(text) => text.clone(),
        PreparedBody::File(path) => format!("@{path}"),
        PreparedBody::Multipart(parts) => parts
            .iter()
            .map(|part| match &part.value {
                PartValue::Text(text) => format!("{}: {text}\n", part.name),
                PartValue::Files(paths) => format!("{}: @{}\n", part.name, paths.join(", @")),
            })
            .collect(),
    };
    SentView {
        method: prepared.method.clone(),
        url: mask.url(&prepared.url),
        headers: mask.pairs(&prepared.headers),
        body: mask.text(&body),
    }
}

fn payload(root: &Path, body: &PreparedBody) -> Result<Payload, String> {
    let mut left = MAX_BODY_FILES;
    Ok(match body {
        PreparedBody::Empty => Payload::Empty,
        PreparedBody::Text(text) => Payload::Bytes(text.clone().into_bytes()),
        PreparedBody::File(path) => Payload::Bytes(collection::body_file(root, path, &mut left)?),
        PreparedBody::Multipart(parts) => Payload::Multipart(
            parts
                .iter()
                .map(|part| {
                    let files = match &part.value {
                        PartValue::Text(_) => Vec::new(),
                        PartValue::Files(paths) => paths
                            .iter()
                            .map(|path| {
                                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                                collection::body_file(root, path, &mut left)
                                    .map(|bytes| (name.to_string(), bytes))
                            })
                            .collect::<Result<_, _>>()?,
                    };
                    Ok((part.clone(), files))
                })
                .collect::<Result<_, String>>()?,
        ),
    })
}

fn ca(project: &Path, file: &str) -> Result<Vec<u8>, String> {
    let path = super::absolute(project, file);
    let bad = |why: String| format!("The CA file cannot be read: {why}");
    let meta = std::fs::metadata(&path).map_err(|error| bad(error.to_string()))?;
    if !meta.is_file() || meta.len() > MAX_CA {
        return Err(bad("it is not a PEM file".into()));
    }
    std::fs::read(&path).map_err(|error| bad(error.to_string()))
}

// ── variables ───────────────────────────────────────────────────────

/// Each variable that the request uses, also through another variable and through what it inherits.
pub fn variables(shared: &Shared, ctx: &Ctx, spec: &SendSpec) -> Result<Vec<VariableView>, String> {
    let (loaded, _) = load(shared, ctx, spec)?;
    let scope = loaded.scope(&loaded.secret_values());
    let mask = loaded.mask(&scope);
    let mut names = resolve::names_in(&loaded.request);
    names.extend(resolve::names_in(&inherited(&loaded)));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(name) = names.get(at).cloned() {
        at += 1;
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(value) = scope.values.get(&name)
            && !value.secret
        {
            names.extend(resolve::names(&value.text));
        }
        out.push(view(&loaded, &scope, &mask, name));
    }
    Ok(out)
}

fn view(loaded: &Loaded, scope: &Scope, mask: &Mask, name: String) -> VariableView {
    let held = scope.values.get(&name);
    let secret = held.map_or_else(
        || scope.unset_secrets.contains(&name) || loaded.env.is_secret(&name),
        |value| value.secret,
    );
    let expanded = scope.expand(&format!("{{{{{name}}}}}"));
    // Its own name comes back when its value leads to itself.
    let resolved = match &expanded {
        Ok(_) => true,
        Err(missing) => !missing.contains(&name),
    };
    let value = held.filter(|_| !secret && resolved).map(|value| {
        let shown = match &expanded {
            Ok(expanded) if expanded.secrets.is_empty() => &expanded.text,
            // It holds a secret, or a name with no value: its own text says which.
            _ => &value.text,
        };
        mask.text(shown)
    });
    VariableView {
        layer: held.filter(|_| resolved).map(|value| value.layer),
        name,
        secret,
        value,
    }
}

/// The headers and the auth that the request takes from its folders and its collection.
fn inherited(loaded: &Loaded) -> Request {
    let mut out = Request::default();
    let mut auth = loaded.request.auth.clone();
    for defaults in loaded
        .folders
        .iter()
        .rev()
        .chain(std::iter::once(&loaded.collection))
    {
        for header in defaults.headers.iter().filter(|header| !header.disabled) {
            let nearer = loaded
                .request
                .headers
                .iter()
                .chain(&out.headers)
                .any(|held| !held.disabled && held.name.eq_ignore_ascii_case(&header.name));
            if !nearer {
                out.headers.push(header.clone());
            }
        }
        if auth == Auth::Inherit {
            auth = defaults.auth.clone();
        }
    }
    out.auth = auth;
    out
}

// ── curl ────────────────────────────────────────────────────────────

/// The request as a bash curl command, with `{{name}}` for each secret.
///
/// Each secret is resolved as a plain word first and named after that. Braces would not live
/// through the URL's encoding, and a value that names itself is a cycle.
pub fn curl(shared: &Shared, ctx: &Ctx, spec: &SendSpec) -> Result<String, String> {
    let (loaded, _) = load(shared, ctx, spec)?;
    let words: BTreeMap<String, String> = loaded
        .env
        .declared_secrets()
        .into_iter()
        .enumerate()
        .map(|(at, name)| (name, format!("kubiqsecret{at}word")))
        .collect();
    let mask = loaded.mask(&loaded.scope(&loaded.secret_values()));
    let mut prepared = resolve::prepare(
        &loaded.request,
        &loaded.folders,
        &loaded.collection,
        &loaded.scope(&words),
    )
    .map_err(|error| mask.text(&error.to_string()))?;
    // A basic credential is Base64, so a word in it cannot be named. curl's own option can.
    let user = prepared.headers.iter().position(|(name, value)| {
        name.eq_ignore_ascii_case("authorization")
            && basic(value).is_some_and(|user| words.values().any(|word| user.contains(word)))
    });
    let user = user.and_then(|at| basic(&prepared.headers.remove(at).1));
    let mut out = curl::write(&prepared);
    if let Some(user) = user {
        out.push_str(&format!(" -u '{}'", user.replace('\'', "'\\''")));
    }
    for (name, word) in &words {
        out = out.replace(word, &format!("{{{{{name}}}}}"));
    }
    Ok(mask.text(&out))
}
