//! The `kubiq-store-read` and `kubiq-store-write` servers: an agent's way into a project's object
//! stores (S3, Azure Blob, SFTP).
//!
//! Both answer the reading tools: `connections`, `roots`, `list`, `stat`, `read_text` and
//! `download`. `upload`, `delete`, `copy`, `mkdir` and `presign` are the write server's alone
//! ([`write_only`]). What an agent may touch is the user's choice per connection
//! (`StoreAgentAccess`, set in the connection form, kept in `data-local.toml`): the read server
//! sees every `ro` and `rw` connection, the write server `rw` connections only. The host enforces
//! both again in [`AgentData`], and the session's gate refuses a change on a read-only connection.
//!
//! **No destructive change runs before the user applies it** (`D262`). `upload`, `delete` and
//! `copy` file a [`confirm::StoreWrite`] and arm a confirm dialog for the end of the turn. The
//! outcome is the agent's next prompt. `mkdir` and `presign` run at once.
//!
//! **Every call goes through the `data` service** ([`AgentData`]): the same messages, sessions and
//! guarded project paths a window uses. `download` and `upload` take a project-relative path, and
//! the session refuses one that leaves the project.
//!
//! Each call runs on a thread of its own ([`super::ServiceReach`]), at most [`MAX_CALLS`] at once.
//! Answers are TOON, as the SQL servers' are; `read_text` answers the text itself.

pub mod confirm;
pub(crate) mod space;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use kubiq_proto::ids::ProjectId;
use kubiq_proto::store::{
    ObjRef, StoreAgentAccess, StoreConnection, StoreErrorKind, StoreFailure, StoreOutcome,
};
use kubiq_proto::work::AgentId;
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::{KUBIQ_STORE_READ, KUBIQ_STORE_WRITE};
use super::registry::AgentFacts;
use super::space_user::SpaceUser;
use super::sql::confirm::Caller;
use super::sql::encode::OUTPUT_CAP;
use crate::armed::Armed;
use crate::data::agent::AgentData;
use confirm::{Change, StoreWrite, StoreWrites};
use space::Act;

/// The most store calls served at once; the next is refused as busy.
pub const MAX_CALLS: usize = 8;
/// The most bytes `read_text` answers: the SQL servers' output cap.
pub const TEXT_CAP: u64 = OUTPUT_CAP as u64;
/// The most objects one `delete` names.
pub const MAX_DELETE: usize = 100;
/// `presign`'s validity when the agent names none, and the most it may ask (seven days).
const DEFAULT_TTL: u64 = 3_600;
const MAX_TTL: u64 = 7 * 24 * 3_600;

/// How the store tools reach the object stores. Cheap to clone; every clone shares one count of
/// calls in flight and one table of changes waiting for the user.
#[derive(Clone)]
pub struct StoreReach {
    pub data: AgentData,
    armed: Arc<Armed>,
    /// The changes waiting for the user. The coordinator decides and takes them.
    pub writes: Arc<StoreWrites>,
    inflight: Arc<AtomicUsize>,
    /// The user of the space that calls. `data` then holds only what this user selected.
    space: Option<SpaceUser>,
}

impl StoreReach {
    pub fn new(data: AgentData, armed: Arc<Armed>) -> Self {
        Self {
            data,
            armed,
            writes: Arc::new(StoreWrites::default()),
            inflight: Arc::new(AtomicUsize::new(0)),
            space: None,
        }
    }

    /// A place for one more call.
    fn claim(&self) -> Result<Slot, String> {
        if self.inflight.fetch_add(1, Ordering::SeqCst) >= MAX_CALLS {
            self.inflight.fetch_sub(1, Ordering::SeqCst);
            return Err(format!(
                "busy: {MAX_CALLS} storage calls are already running; wait for one to finish and \
                 retry"
            ));
        }
        Ok(Slot(Arc::clone(&self.inflight)))
    }

    /// The two servers, as the listener serves them.
    pub fn services(&self) -> [ServiceReach; 2] {
        let serve = |write: bool| {
            let reach = self.clone();
            ServiceReach {
                slug: if write {
                    KUBIQ_STORE_WRITE
                } else {
                    KUBIQ_STORE_READ
                },
                call: Arc::new(move |tool, args, facts| call(write, tool, args, facts, &reach)),
            }
        };
        [serve(false), serve(true)]
    }
}

/// A claimed place among the [`MAX_CALLS`]; released on drop.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Call one tool. `write` is whether this is the write server.
pub fn call(
    write: bool,
    tool: &str,
    arguments: &Value,
    facts: &AgentFacts,
    reach: &StoreReach,
) -> Result<Value, String> {
    if !write && write_only(tool) {
        return Err(format!("unknown tool: {tool}"));
    }
    let slot = reach.claim()?;
    // A space gives its place back while its user reads a dialog.
    let (_slot, facts) = match facts.space_user.clone() {
        None => (Some(slot), facts.clone()),
        Some(user) => {
            let again = reach.clone();
            let facts = AgentFacts {
                space_user: Some(user.holding(slot, move || again.claim())),
                ..facts.clone()
            };
            (None, facts)
        }
    };
    let who = Who::new(&facts)?;
    let scoped = space::scoped(&facts, &who, reach)?;
    let reach = scoped.as_ref().unwrap_or(reach);
    let args = Args(arguments);
    match tool {
        "connections" => connections(write, &who, reach),
        "roots" => roots(write, &who, &args, reach),
        "list" => list(write, &who, &args, reach),
        "stat" => stat(write, &who, &args, reach),
        "read_text" => read_text(write, &who, &args, reach),
        "download" => download(write, &who, &args, reach),
        "upload" => upload(&who, &args, reach),
        "delete" => delete(&who, &args, reach),
        "copy" => copy(&who, &args, reach),
        "mkdir" => mkdir(&who, &args, reach),
        "presign" => presign(&who, &args, reach),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// The tools only the write server answers.
pub fn write_only(tool: &str) -> bool {
    matches!(tool, "upload" | "delete" | "copy" | "mkdir" | "presign")
}

// ── who is asking, and with what ──────────────────────────────────────────────────────────────

struct Who {
    key: String,
    title: String,
    project: ProjectId,
    path: PathBuf,
    visits: Option<String>,
}

impl Who {
    fn new(facts: &AgentFacts) -> Result<Self, String> {
        let project = facts
            .project
            .id
            .parse::<ProjectId>()
            .map_err(|_| "this agent's project is not one the host knows".to_string())?;
        Ok(Self {
            key: facts.key.clone(),
            title: facts.name.clone(),
            project,
            path: PathBuf::from(&facts.project.path),
            visits: facts.visits.then(|| facts.project.name.clone()),
        })
    }

    /// The caller as a change keeps it. A change is confirmed in the calling conversation's own
    /// dialog, so a terminal pane, which has none, cannot make one.
    fn caller(&self) -> Result<Caller, String> {
        let agent: AgentId = self.key.parse().map_err(|_| {
            "a storage change needs the user's confirmation in the calling conversation, and this \
             agent is a terminal pane with no conversation to ask in"
                .to_string()
        })?;
        Ok(Caller {
            agent,
            key: self.key.clone(),
            title: self.title.clone(),
            project: self.project,
            path: self.path.clone(),
            visits: self.visits.clone(),
        })
    }
}

struct Args<'a>(&'a Value);

impl Args<'_> {
    fn optional(&self, name: &str) -> Result<Option<String>, String> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.is_empty() => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("'{name}' must be a string")),
        }
    }

    fn required(&self, name: &str) -> Result<String, String> {
        self.optional(name)?
            .ok_or_else(|| format!("'{name}' is required"))
    }

    fn integer(&self, name: &str, min: u64, max: u64) -> Result<Option<u64>, String> {
        match self.0.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => match v.as_u64() {
                Some(n) if (min..=max).contains(&n) => Ok(Some(n)),
                _ => Err(format!("'{name}' must be an integer from {min} to {max}")),
            },
        }
    }

    /// The object a call names: `root` and `key`.
    fn object(&self) -> Result<ObjRef, String> {
        Ok(ObjRef::new(self.required("root")?, self.required("key")?))
    }
}

fn access_label(access: StoreAgentAccess) -> &'static str {
    match access {
        StoreAgentAccess::None => "none",
        StoreAgentAccess::Ro => "read",
        StoreAgentAccess::Rw => "write",
    }
}

/// The connections this server shows: `ro` and `rw` on the read server, `rw` on the write one.
fn eligible(write: bool, who: &Who, reach: &StoreReach) -> Vec<StoreConnection> {
    reach
        .data
        .connections(who.project)
        .into_iter()
        .filter(|c| !write || c.agent == StoreAgentAccess::Rw)
        .collect()
}

/// Which connection a call means: the one named (by name, then id), else the only one there is.
fn resolve(
    write: bool,
    who: &Who,
    args: &Args,
    reach: &StoreReach,
) -> Result<StoreConnection, String> {
    let all = reach.data.connections(who.project);
    let usable = |c: &StoreConnection| !write || c.agent == StoreAgentAccess::Rw;
    if let Some(wanted) = args.optional("connection")? {
        let found = all
            .iter()
            .find(|c| c.name == wanted)
            .or_else(|| all.iter().find(|c| c.id.to_string() == wanted));
        return match found {
            Some(conn) if usable(conn) => Ok(conn.clone()),
            Some(conn) => Err(format!(
                "connection '{}' is read-only for agents; this server changes only connections \
                 the user marked read-write. Use the kubiq-store-read server to read it",
                conn.name
            )),
            None => Err(format!(
                "no storage connection named '{wanted}' is open to agents; call connections to \
                 see the ones you may use"
            )),
        };
    }
    let usable: Vec<&StoreConnection> = all.iter().filter(|c| usable(c)).collect();
    match usable.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(
            "no storage connection is open to agents on this server; the user chooses \
                   agent access in the connection form"
                .to_string(),
        ),
        many => Err(format!(
            "'connection' is required: {} connections are open ({})",
            many.len(),
            many.iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// A connection the write server may change: `rw`, and not read-only.
fn writable(who: &Who, args: &Args, reach: &StoreReach) -> Result<StoreConnection, String> {
    let conn = resolve(true, who, args, reach)?;
    if conn.read_only {
        return Err(format!(
            "read-only: storage connection '{}' is read-only, and nothing can change it",
            conn.name
        ));
    }
    Ok(conn)
}

fn failure_text(failure: &StoreFailure) -> String {
    let kind = match failure.kind {
        StoreErrorKind::Config => "configuration",
        StoreErrorKind::Connect => "connection",
        StoreErrorKind::Denied => "denied",
        StoreErrorKind::NotFound => "not found",
        StoreErrorKind::Unsupported => "unsupported",
        StoreErrorKind::ReadOnly => "read-only",
        StoreErrorKind::Cancelled => "cancelled",
        StoreErrorKind::Other => "error",
        StoreErrorKind::NeedsConsent => "needs consent",
        StoreErrorKind::NotSignedIn => "not signed in",
        StoreErrorKind::Unavailable => "unavailable",
    };
    match &failure.consent_url {
        Some(url) => format!(
            "{kind}: {} (the user grants consent at {url})",
            failure.message
        ),
        None => format!("{kind}: {}", failure.message),
    }
}

fn toon_of(value: &Value) -> Result<Value, String> {
    toon_format::encode(value, &toon_format::EncodeOptions::default())
        .map(Value::String)
        .map_err(|error| format!("the answer could not be encoded: {error}"))
}

// ── the reading tools ─────────────────────────────────────────────────────────────────────────

fn connections(write: bool, who: &Who, reach: &StoreReach) -> Result<Value, String> {
    let rows: Vec<Value> = eligible(write, who, reach)
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "driver": c.driver,
                "access": access_label(c.agent),
                "read_only": c.read_only,
            })
        })
        .collect();
    toon_of(&json!({ "connections": rows }))
}

fn roots(write: bool, who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = resolve(write, who, args, reach)?;
    let roots = reach
        .data
        .roots(who.project, &who.path, conn.id)
        .map_err(|f| failure_text(&f))?;
    let rows: Vec<Value> = roots
        .iter()
        .map(|r| json!({"name": r.name, "created": r.created}))
        .collect();
    toon_of(&json!({"connection": conn.name, "roots": rows}))
}

fn list(write: bool, who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = resolve(write, who, args, reach)?;
    let root = args.required("root")?;
    let prefix = args.optional("prefix")?.unwrap_or_default();
    let listing = reach
        .data
        .list(
            who.project,
            &who.path,
            conn.id,
            root.clone(),
            prefix.clone(),
            args.optional("cursor")?,
        )
        .map_err(|f| failure_text(&f))?;
    let rows: Vec<Value> = listing
        .entries
        .iter()
        .map(|e| {
            json!({
                "name": e.name,
                "key": e.key,
                "kind": format!("{:?}", e.kind).to_lowercase(),
                "size": e.size,
                "modified": e.modified,
            })
        })
        .collect();
    toon_of(&json!({
        "connection": conn.name,
        "root": root,
        "prefix": prefix,
        "entries": rows,
        "cursor": listing.cursor,
    }))
}

fn stat(write: bool, who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = resolve(write, who, args, reach)?;
    let at = args.object()?;
    let meta = reach
        .data
        .stat(who.project, &who.path, conn.id, at.clone())
        .map_err(|f| failure_text(&f))?;
    let extra: Vec<Value> = meta
        .extra
        .iter()
        .map(|(k, v)| json!({"name": k, "value": v}))
        .collect();
    toon_of(&json!({
        "connection": conn.name,
        "root": at.root,
        "key": at.key,
        "size": meta.size,
        "modified": meta.modified,
        "etag": meta.etag,
        "content_type": meta.content_type,
        "extra": extra,
    }))
}

/// Whether `bytes` read as text: valid UTF-8 with no NUL.
pub fn text_of(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.contains(&0) {
        return Err(
            "binary: the object holds NUL bytes; use download to copy it into the \
                    project"
                .to_string(),
        );
    }
    String::from_utf8(bytes).map_err(|_| {
        "binary: the object is not UTF-8 text; use download to copy it into the project".to_string()
    })
}

fn too_large(size: u64, cap: u64) -> String {
    format!(
        "too large: the object has {size} bytes and read_text answers at most {cap}; use download \
         to copy it into the project"
    )
}

fn read_text(write: bool, who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = resolve(write, who, args, reach)?;
    let at = args.object()?;
    let cap = args.integer("max_bytes", 1, TEXT_CAP)?.unwrap_or(TEXT_CAP);
    let meta = reach
        .data
        .stat(who.project, &who.path, conn.id, at.clone())
        .map_err(|f| failure_text(&f))?;
    if meta.size > cap {
        return Err(too_large(meta.size, cap));
    }
    // One byte past the cap, so an object that grew since the stat is seen.
    let head = reach
        .data
        .read(who.project, &who.path, conn.id, at, cap + 1)
        .map_err(|f| failure_text(&f))?;
    if head.bytes.len() as u64 > cap {
        return Err(too_large(head.bytes.len() as u64, cap));
    }
    text_of(head.bytes).map(Value::String)
}

fn download(write: bool, who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = resolve(write, who, args, reach)?;
    let at = args.object()?;
    let rel = project_path(&args.required("path")?)?;
    let outcome = reach
        .data
        .download(who.project, &who.path, conn.id, at.clone(), rel)
        .map_err(|f| failure_text(&f))?;
    match outcome {
        StoreOutcome::Downloaded { rel_path, bytes } => toon_of(&json!({
            "connection": conn.name,
            "root": at.root,
            "key": at.key,
            "path": rel_path,
            "bytes": bytes,
        })),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// A project path as the agent named it, refused when it is absolute or climbs out. The session
/// resolves it inside the project again ([`crate::files::path`]), which is the guard that counts.
fn project_path(path: &str) -> Result<String, String> {
    let p = Path::new(path);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "'{path}' leaves the project; name a path relative to the project folder"
        ));
    }
    Ok(path.to_string())
}

// ── the write server's tools ──────────────────────────────────────────────────────────────────

/// File `change` for the user's confirmation and say so. A space gets the result at once, because its
/// user answers now.
fn file(
    who: &Who,
    reach: &StoreReach,
    tool: &'static str,
    conn: StoreConnection,
    change: Change,
) -> Result<Value, String> {
    if let Some(user) = &reach.space {
        return space::confirmed(user, who, reach, &conn, Act::Do(change));
    }
    let write = StoreWrite {
        caller: who.caller()?,
        tool,
        conn,
        change,
        decision: None,
    };
    let summary = write.question().question;
    reach.writes.file(&reach.armed, write)?;
    toon_of(&json!({
        "status": "pending",
        "asked": summary,
        "next": "End your turn. The user is asked to Apply or Reject the change when it ends, and \
                 the outcome arrives as your next message.",
    }))
}

fn upload(who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = writable(who, args, reach)?;
    let at = args.object()?;
    let src = project_path(&args.required("path")?)?;
    let source = crate::files::path::resolve_for_open(&who.path, &src)
        .map_err(|error| format!("'{src}' cannot be read: {error:?}"))?;
    let bytes = std::fs::metadata(&source)
        .map_err(|error| format!("'{src}' cannot be read: {error}"))?
        .len();
    file(
        who,
        reach,
        "upload",
        conn,
        Change::Upload { at, src, bytes },
    )
}

fn delete(who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = writable(who, args, reach)?;
    let root = args.required("root")?;
    let keys: Vec<String> = match args.0.get("keys") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|k| match k {
                Value::String(s) if !s.is_empty() => Ok(s.clone()),
                _ => Err("'keys' must hold non-empty strings".to_string()),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err("'keys' is required: an array of object keys".to_string()),
    };
    if keys.is_empty() || keys.len() > MAX_DELETE {
        return Err(format!("'keys' must hold 1 to {MAX_DELETE} keys"));
    }
    let at = keys
        .into_iter()
        .map(|k| ObjRef::new(root.clone(), k))
        .collect();
    file(who, reach, "delete", conn, Change::Delete { at })
}

fn copy(who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = writable(who, args, reach)?;
    let from = args.object()?;
    let to = ObjRef::new(
        args.optional("to_root")?
            .unwrap_or_else(|| from.root.clone()),
        args.required("to_key")?,
    );
    file(who, reach, "copy", conn, Change::Copy { from, to })
}

fn mkdir(who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = writable(who, args, reach)?;
    let at = args.object()?;
    if let Some(user) = &reach.space {
        return space::confirmed(user, who, reach, &conn, Act::Make(at));
    }
    reach
        .data
        .mkdir(who.project, &who.path, conn.id, at.clone())
        .map_err(|f| failure_text(&f))?;
    toon_of(&json!({"connection": conn.name, "root": at.root, "key": at.key, "made": true}))
}

fn presign(who: &Who, args: &Args, reach: &StoreReach) -> Result<Value, String> {
    let conn = writable(who, args, reach)?;
    let at = args.object()?;
    let ttl = args.integer("ttl_secs", 1, MAX_TTL)?.unwrap_or(DEFAULT_TTL);
    let outcome = reach
        .data
        .presign(who.project, &who.path, conn.id, at.clone(), ttl)
        .map_err(|f| failure_text(&f))?;
    match outcome {
        StoreOutcome::Url(url) => toon_of(&json!({
            "connection": conn.name,
            "root": at.root,
            "key": at.key,
            "url": url,
            "ttl_secs": ttl,
        })),
        other => Err(format!("unexpected answer: {other:?}")),
    }
}

/// Run one applied change and say how it went. Called by the coordinator's settle thread.
pub fn run_confirmed(reach: &StoreReach, write: &StoreWrite) -> String {
    let caller = &write.caller;
    let (project, path, id) = (caller.project, caller.path.as_path(), write.conn.id);
    let result = match &write.change {
        Change::Upload { at, src, .. } => {
            reach
                .data
                .upload(project, path, id, at.clone(), src.clone())
        }
        Change::Delete { at } => reach.data.delete(project, path, id, at.clone()),
        Change::Copy { from, to } => reach.data.copy(project, path, id, from.clone(), to.clone()),
    };
    match result {
        Ok(_) => "Done.".to_string(),
        Err(failure) => format!("It failed. {}", failure_text(&failure)),
    }
}

#[cfg(test)]
mod tests;
