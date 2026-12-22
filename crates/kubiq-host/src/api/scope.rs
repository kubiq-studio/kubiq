//! What a request is resolved against: the chosen environment with what it extends, this machine's
//! values, the secrets, and the folders above the request. And the mask over what comes out.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use kubiq_http::mask::Masker;
use kubiq_http::model::{Defaults, Environment, Request};
use kubiq_http::resolve::{Layers, Prepared, Scope, origin};
use kubiq_http::{model, read};
use kubiq_proto::api::SendSpec;
use kubiq_proto::ids::ApiSourceId;

use super::Ctx;
use super::collection::{self, EnvFile};
use super::secrets::Held;
use super::values::{EnvValues, Values};

/// A secret in force, and the environment that holds its value. The environment is not always the
/// chosen one: `staging` can extend `base`, which has the token. An allowed origin belongs to the
/// value, so it is filed with the holder.
pub struct SecretUse {
    pub holder: String,
    pub value: String,
}

/// The chosen environment.
#[derive(Default)]
pub struct Env {
    /// It, then what it extends. Empty when the collection has no environment of that name.
    pub chain: Vec<Environment>,
    pub machine: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, SecretUse>,
    /// Each secret value of the chain, used or not: what the mask hides.
    hidden: Vec<String>,
}

impl Env {
    pub fn load(
        files: &[EnvFile],
        source: ApiSourceId,
        values: &Values,
        held: &[Held],
        name: &str,
    ) -> Result<Self, String> {
        let mut chain: Vec<Environment> = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some(name.to_string());
        while let Some(name) = next.take() {
            if !seen.insert(name.clone()) {
                break;
            }
            let Some(file) = files.iter().find(|file| file.name == name) else {
                break;
            };
            let mut env = file
                .read
                .clone()
                .map_err(|why| format!("The environment {name} cannot be read: {why}"))?;
            env.name = name;
            next = env.extends.clone();
            chain.push(env);
        }

        let mut out = Self::default();
        // The nearest environment that says something about a name decides it, so a machine value
        // of `base` does not win over a value that `staging` has in its own file.
        let mut decided: HashSet<&str> = HashSet::new();
        for env in &chain {
            for (name, value) in &values.of(source, &env.name).values {
                if !decided.contains(name.as_str()) {
                    out.machine
                        .entry(name.clone())
                        .or_insert_with(|| value.clone());
                }
            }
            decided.extend(
                env.variables
                    .iter()
                    .filter(|variable| !variable.disabled)
                    .map(|variable| variable.name.as_str()),
            );
        }
        for (name, secret) in declared(&chain) {
            if !secret {
                continue;
            }
            let found = chain.iter().find_map(|env| {
                held.iter()
                    .find(|held| held.key.environment == env.name && held.key.name == name)
            });
            if let Some(found) = found {
                out.secrets.insert(
                    name.to_string(),
                    SecretUse {
                        holder: found.key.environment.clone(),
                        value: found.value.clone(),
                    },
                );
            }
        }
        out.hidden = held
            .iter()
            .filter(|held| seen.contains(&held.key.environment))
            .map(|held| held.value.clone())
            .collect();
        out.chain = chain;
        Ok(out)
    }

    /// Whether the nearest declaration of `name` says that it is a secret.
    pub fn is_secret(&self, name: &str) -> bool {
        declared(&self.chain).get(name).copied().unwrap_or_default()
    }

    /// The secrets the environment declares, itself or through what it extends.
    pub fn declared_secrets(&self) -> Vec<String> {
        declared(&self.chain)
            .into_iter()
            .filter(|(_, secret)| *secret)
            .map(|(name, _)| name.to_string())
            .collect()
    }
}

/// Each name the chain declares, and whether the nearest declaration is a secret.
fn declared(chain: &[Environment]) -> BTreeMap<&str, bool> {
    let mut out = BTreeMap::new();
    for variable in chain.iter().flat_map(|env| &env.variables) {
        if !variable.disabled {
            out.entry(variable.name.as_str()).or_insert(variable.secret);
        }
    }
    out
}

/// A request with everything it inherits.
pub struct Loaded {
    pub request: Request,
    pub example: Option<String>,
    pub folders: Vec<Defaults>,
    pub collection: Defaults,
    pub env: Env,
    /// This machine's marks of the chosen environment.
    pub marks: EnvValues,
    built_in: BTreeMap<String, String>,
}

impl Loaded {
    /// Read all that `spec` names, from the collection at `root`.
    pub fn load(
        ctx: &Ctx,
        held: &[Held],
        values: &Values,
        root: &Path,
        spec: &SendSpec,
    ) -> Result<Self, String> {
        let rel = collection::clean(&spec.file.path)?;
        let opened;
        let text = match &spec.text {
            Some(text) => text,
            None => {
                opened = collection::open(root, &rel)?.text;
                &opened
            }
        };
        let request = read::request(text).map_err(|error| error.to_string())?;
        let example = match spec.example {
            Some(at) => Some(
                request
                    .examples
                    .get(at)
                    .ok_or("The request does not have that example any more.")?
                    .name
                    .clone(),
            ),
            None => None,
        };
        let folders = collection::folders_of(&rel)
            .iter()
            .map(|folder| collection::group(root, Some(folder)).map(|group| group.defaults))
            .collect::<Result<_, _>>()?;
        let collection = collection::group(root, None)?.defaults;
        let source = spec.file.source;
        let (env, marks) = match &spec.environment {
            Some(name) => (
                Env::load(&collection::environments(root), source, values, held, name)?,
                values.of(source, name),
            ),
            None => (Env::default(), EnvValues::new(source, "")),
        };
        Ok(Self {
            request: request.with_example(spec.example),
            example,
            folders,
            collection,
            env,
            marks,
            built_in: built_in(ctx),
        })
    }

    /// The scope, with `secret` as the value of each secret that has one.
    pub fn scope(&self, secrets: &BTreeMap<String, String>) -> Scope {
        Scope::build(Layers {
            request: &self.request.variables,
            machine: Some(&self.env.machine),
            secrets: Some(secrets),
            environments: &self.env.chain,
            folders: &self.folders,
            collection: Some(&self.collection),
            built_in: Some(&self.built_in),
        })
    }

    /// The mask: each secret of the environment, and each value that `scope` calls a secret. A file
    /// can declare a name secret while another layer gives its value.
    pub fn mask(&self, scope: &Scope) -> Mask {
        let mut hidden = self.env.hidden.clone();
        for (name, value) in scope.values.iter().filter(|(_, value)| value.secret) {
            hidden.push(value.text.clone());
            if let Ok(expanded) = scope.expand(&format!("{{{{{name}}}}}")) {
                hidden.push(expanded.text);
            }
        }
        Mask::new(hidden)
    }

    /// An origin as the person sees it and as it is filed. Only a value that this machine holds is
    /// hidden, because a file can call any text a secret. Two hidden hosts look the same, so a
    /// fingerprint of the real one follows: an answer for one must not allow another.
    pub fn origin(&self, origin: &str) -> String {
        let mut hidden = self.env.hidden.clone();
        hidden.extend(
            self.env
                .machine
                .iter()
                .filter(|(name, _)| self.env.is_secret(name))
                .map(|(_, value)| value.clone()),
        );
        let shown = Mask::new(hidden).origin(origin);
        if shown == origin {
            return shown;
        }
        let digest = ring::digest::digest(&ring::digest::SHA256, origin.as_bytes());
        let mark: String = digest.as_ref()[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("{shown} (host {mark})")
    }

    pub fn secret_values(&self) -> BTreeMap<String, String> {
        self.env
            .secrets
            .iter()
            .map(|(name, secret)| (name.clone(), secret.value.clone()))
            .collect()
    }
}

fn built_in(ctx: &Ctx) -> BTreeMap<String, String> {
    let now = chrono::Utc::now();
    let mut out = BTreeMap::from([
        ("$uuid".to_string(), uuid()),
        ("$timestamp".to_string(), now.timestamp().to_string()),
        (
            "$isoTimestamp".to_string(),
            now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        ),
        ("kubiq.workspace".to_string(), ctx.workspace.clone()),
    ]);
    #[cfg(feature = "git")]
    if let Some(branch) = crate::git::worktree::head_branch(&ctx.project_path) {
        out.insert("kubiq.branch".to_string(), branch);
    }
    out
}

/// A random UUID, version 4.
fn uuid() -> String {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 16];
    // A machine with no randomness has no TLS either, so the send fails on its own.
    let _ = ring::rand::SystemRandom::new().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The mask over all that is kept, logged or shown as sent.
pub struct Mask {
    values: Vec<String>,
    text: Masker,
    /// A URL's host is in lower case, so a secret in it is looked for in lower case too.
    host: Masker,
}

impl Mask {
    fn new(values: Vec<String>) -> Self {
        let lower: Vec<String> = values.iter().map(|value| value.to_lowercase()).collect();
        Self {
            text: Masker::new(values.iter().map(String::as_str)),
            host: Masker::new(lower.iter().map(String::as_str)),
            values,
        }
    }

    /// The mask with each credential of the request too, also one that is typed in the file. A basic
    /// one is `user:password` in Base64, which no single secret matches.
    pub fn with_auth(&self, prepared: &Prepared) -> Self {
        let mut values = self.values.clone();
        values.extend(prepared.query_key.clone());
        for (at, (name, value)) in prepared.headers.iter().enumerate() {
            if !name.eq_ignore_ascii_case("authorization") {
                // A value with a known secret in it is masked already, and the rest of it can show.
                if prepared.secret_headers.contains(&at) && self.text(value) == *value {
                    values.push(value.clone());
                }
                continue;
            }
            let credential = value
                .split_once(' ')
                .map_or(value.as_str(), |(_, rest)| rest);
            values.push(credential.trim().to_string());
            values.extend(basic(value));
        }
        Self::new(values)
    }

    pub fn text(&self, text: &str) -> String {
        self.text.mask(text)
    }

    /// The start of a long text, masked, and whether it was cut. `most` bytes at the most come back.
    /// The cut can fall inside a secret, so the masked text loses its end too.
    pub fn start(&self, text: &str, most: usize) -> (String, bool) {
        // A byte of a value is at most 8 bytes in a text, and a mask can be longer than a value.
        let longest = self.values.iter().map(String::len).max().unwrap_or(0);
        let margin = 24 * longest + 64;
        if text.len() <= most + margin {
            let mut out = self.text(text);
            let cut = out.len() > most;
            out.truncate(out.floor_char_boundary(most));
            return (out, cut);
        }
        let mut out = self.text(&text[..text.floor_char_boundary(most + margin)]);
        out.truncate(out.floor_char_boundary(out.len().saturating_sub(margin).min(most)));
        (out, true)
    }

    fn origin(&self, origin: &str) -> String {
        self.text.mask(&self.host.mask(origin))
    }

    pub fn url(&self, url: &str) -> String {
        let shown = match origin(url) {
            Some(plain) => {
                let hidden = self.origin(&plain);
                if url.to_lowercase().starts_with(&plain) && url.is_char_boundary(plain.len()) {
                    format!("{hidden}{}", &url[plain.len()..])
                } else if hidden != plain {
                    // The host holds a secret and is written in some other way: show no path.
                    hidden
                } else {
                    url.to_string()
                }
            }
            None => url.to_string(),
        };
        self.text.mask(&shown)
    }

    pub fn pairs(&self, pairs: &[(String, String)]) -> Vec<model::Pair> {
        pairs
            .iter()
            .map(|(name, value)| model::Pair::new(self.text(name), self.text(value)))
            .collect()
    }
}

/// `user:password` out of a `Basic` header's value.
pub fn basic(value: &str) -> Option<String> {
    use base64::Engine as _;
    let (scheme, rest) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(rest.trim())
        .ok()?;
    String::from_utf8(bytes).ok()
}
