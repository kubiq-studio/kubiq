//! A destination as text, and text as a destination.
//!
//! ```text
//! kubiq://<project-id>[@<workspace>]/<view>[/<item>][?lens=<lens>][#<locus>]
//! ```
//!
//! **A workspace is written after the project** (`inbox-unified-explorer` §11), and only on a
//! project file or folder. The stable spelling is the workspace's root id. The main workspace's root
//! id is the project's own. A branch name is read too, with its `/` written `%2F`. A link with no
//! workspace means the workspace on screen.
//!
//! **A project file is a node address** (`inbox-unified-explorer` §8.1): `files/<path>` names it
//! whatever screen shows it, and `?lens=<slug>` names the lens to prefer. `ide/<path>` is the
//! older form. It reads as `files/<path>?lens=ide`, and the printer writes that pair as `ide/`, so
//! an old link and a new one name the same destination.
//!
//! **The view slug decides the arity, not the number of segments.** That is the whole trick: a
//! file path is many segments and a pane id is one, and only the slug in front of them says which
//! to expect — so `ide/crates/kubiq/src/app/nav.rs` is unambiguous without escaping a single `/`.
//!
//! **The project is written as its id.** A name is not stable and a bookmark from three weeks ago
//! needs one that is; the name is what gets *drawn*, never what gets written.
//!
//! **Parsing is total.** A string that is not a link is [`NotALink`] and nothing else happens —
//! no error, no toast, no partial arrival at the project it happened to name.

use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

use kubiq_proto::ids::{PaneId, ProjectId, SessionId, TaskId};
use kubiq_proto::work::AgentId;

use super::{Destination, Locus, View};
use crate::state::dock::ChatId;
use crate::state::teams::{TeamsInspectorTab, TeamsSelection};

const SCHEME: &str = "kubiq://";

/// The project segment that means *whichever project is open*, rather than naming one.
///
/// Help content ships before it knows any project's ULID, so it can never write one; a page that
/// links to `kubiq://./git` opens git mode in whatever project is on screen, and is inert when
/// there is none. See [`parse_link`].
const HERE: &str = ".";

/// The source slug of the project files in a node address.
const FILES: &str = "files";

/// The query key that names a preferred lens.
const LENS_KEY: &str = "lens=";

/// The IDE lens's slug, which the older `ide/` form implies.
const IDE_LENS: &str = "ide";

/// The Explorer lens was called "All" before it was renamed. A link with the old slug reads as the
/// new one, so a saved or shared link keeps working.
const LEGACY_ALL_LENS: &str = "all";
const EXPLORER_LENS: &str = "explorer";

impl View {
    /// The word this view is written as in a link.
    ///
    /// **One spelling, three readers**: the printer below writes it, [`parse_view`] reads it, and
    /// `view.<slug>` is the context key a help page binds itself to. Renaming a view therefore
    /// renames all three at once, which is the point of there being no second table.
    pub fn slug(&self) -> &'static str {
        match self {
            View::Control => "control",
            View::Kb => "kb",
            View::Git => "git",
            View::Db => "db",
            View::Storage => "storage",
            View::Api => "api",
            View::Logs => "logs",
            View::Ide { .. } => "ide",
            View::Explorer { .. } => "explorer",
            View::Query { .. } => "queries",
            View::Terminal { .. } => "terminal",
            View::Teams { .. } => "teams",
            View::Agents { .. } => "agents",
            View::Tasks { .. } => "tasks",
            View::Chat { .. } => "chat",
            View::Help { .. } => "help",
        }
    }
}

/// This text does not name a place. The only failure the form has, because every call site is an
/// `.ok()` and none of them has anything to say about *why*.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NotALink;

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A file with the IDE lens is the older `ide/` form. Any other file is a node address.
        let lens = match (&self.view, self.lens.as_deref()) {
            (View::Ide { .. }, Some(IDE_LENS)) => None,
            (_, lens) => lens,
        };
        let slug = match (&self.view, self.lens.as_deref()) {
            (View::Ide { .. }, Some(IDE_LENS)) => "ide",
            (View::Ide { .. }, _) => FILES,
            (view, _) => view.slug(),
        };
        write!(f, "{SCHEME}{}", self.project)?;
        if let Some(workspace) = self
            .workspace
            .as_deref()
            .filter(|_| takes_workspace(&self.view))
        {
            write!(f, "@{}", encode_workspace(workspace))?;
        }
        write!(f, "/{slug}")?;
        match &self.view {
            View::Control
            | View::Kb
            | View::Git
            | View::Db
            | View::Storage
            | View::Api
            | View::Logs => {}
            View::Ide { key } => write!(f, "/{}", encode(key))?,
            View::Explorer { path } | View::Query { path } => write!(f, "/{}", encode(path))?,
            View::Terminal { pane } => write!(f, "/{pane}")?,
            View::Help { page } => write!(f, "/{}", encode(page))?,
            View::Teams { selection, tab } => {
                let (kind, id) = match selection {
                    TeamsSelection::Session(id) => ("s", id.to_string()),
                    TeamsSelection::Agent(id) => ("a", id.to_string()),
                    TeamsSelection::Subagent { agent, .. } => ("a", agent.to_string()),
                };
                let tab = match tab {
                    TeamsInspectorTab::Chat => "chat",
                    TeamsInspectorTab::Tasks => "tasks",
                };
                write!(f, "/{kind}:{id}/{tab}")?;
                // The delegate comes last and takes the rest of the link, because a `Task` call's
                // id is the harness's string and nothing here may promise what is in it.
                if let TeamsSelection::Subagent { subagent, .. } = selection {
                    write!(f, "/{}", encode(subagent))?;
                }
            }
            View::Agents { agent } => write!(f, "/{agent}")?,
            View::Tasks { task } => write!(f, "/{task}")?,
            View::Chat { chat } => write!(f, "/{chat}")?,
        }
        if let Some(lens) = lens {
            write!(f, "?{LENS_KEY}{lens}")?;
        }
        if let Some(locus) = &self.locus {
            write!(f, "#{}", print_locus(locus))?;
        }
        Ok(())
    }
}

impl FromStr for Destination {
    type Err = NotALink;

    fn from_str(text: &str) -> Result<Self, NotALink> {
        parse_link(text, None)
    }
}

/// A `kubiq://` link, read against whichever project is open.
///
/// Two forms, and `current` is what tells them apart. `kubiq://<project-id>/<view>` names its
/// project and needs nothing; `kubiq://./<view>` — the project-less form — means *this view, in the
/// current project*, and is what a help page writes, because content that shipped with the binary
/// has never seen a project's ULID. With no project open the project-less form is [`NotALink`] and
/// the click does nothing, which is exactly today's behaviour for anything that names no place.
pub fn parse_link(text: &str, current: Option<ProjectId>) -> Result<Destination, NotALink> {
    let rest = text.trim().strip_prefix(SCHEME).ok_or(NotALink)?;
    // A literal `#` is always the fragment mark: one inside a path is written `%23`.
    let (head, frag) = match rest.find('#') {
        Some(cut) => (&rest[..cut], Some(&rest[cut + 1..])),
        None => (rest, None),
    };
    // The last `?` followed by `lens=` is the query mark. Any other `?` stays part of the path, as
    // it did before links had a query. The printer writes a `?` inside a path as `%3F`.
    let (head, query) = match head
        .rfind('?')
        .filter(|cut| head[cut + 1..].starts_with(LENS_KEY))
    {
        Some(cut) => (&head[..cut], Some(&head[cut + 1..])),
        None => (head, None),
    };
    let mut lens = match query {
        Some(query) => Some(parse_lens(query)?),
        None => None,
    };
    let mut parts = head.splitn(3, '/');
    let named = parts.next().ok_or(NotALink)?;
    // `<project>@<workspace>` names a workspace of the project (§11). An empty name is no link.
    let (named, workspace) = match named.split_once('@') {
        Some((_, "")) => return Err(NotALink),
        Some((named, workspace)) => (named, Some(decode(workspace)?)),
        None => (named, None),
    };
    let project = match named {
        HERE => current.ok_or(NotALink)?,
        id => id.parse().map_err(|_| NotALink)?,
    };
    let slug = parts.next().ok_or(NotALink)?;
    let item = parts.next();
    // `ide/<path>` is `files/<path>?lens=ide`. A query that names a lens of its own wins.
    if slug == "ide" && lens.is_none() {
        lens = Some(IDE_LENS.to_string());
    }
    let view = match slug {
        FILES => parse_view("ide", item)?,
        slug => parse_view(slug, item)?,
    };
    // Only a project file or folder follows the workspace. A store query, the KB and the
    // databases are the project's, and a workspace on them is a different string.
    if workspace.is_some() && !takes_workspace(&view) {
        return Err(NotALink);
    }
    let locus = match frag {
        Some(frag) => parse_locus(&decode(frag)?)?,
        None => None,
    };
    Ok(Destination {
        project,
        view,
        lens,
        workspace,
        locus,
    })
}

/// Whether a view names a node that follows the workspace: a project file or folder (§11).
fn takes_workspace(view: &View) -> bool {
    matches!(view, View::Ide { .. } | View::Explorer { .. })
}

/// A workspace name in the project segment: [`encode`], and `/` and `@` escaped too, so a branch
/// such as `feat/storage` stays one segment (`feat%2Fstorage`).
fn encode_workspace(name: &str) -> String {
    encode(name).replace('/', "%2F").replace('@', "%40")
}

/// The query of a link: `lens=<slug>`, and nothing else. A slug is lowercase letters, digits,
/// `-` and `_`, as a rail mode's is.
fn parse_lens(query: &str) -> Result<String, NotALink> {
    let slug = query.strip_prefix(LENS_KEY).ok_or(NotALink)?;
    let valid = !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if valid {
        Ok(if slug == LEGACY_ALL_LENS {
            EXPLORER_LENS.to_string()
        } else {
            slug.to_string()
        })
    } else {
        Err(NotALink)
    }
}

/// The view a slug names, with whatever followed it — which the slug alone says how to read.
fn parse_view(slug: &str, item: Option<&str>) -> Result<View, NotALink> {
    // The screens that name nothing. A trailing segment is not a refinement of them, it is a
    // different string, so it is not a link.
    let none = |view: View| match item {
        None => Ok(view),
        Some(_) => Err(NotALink),
    };
    // Exactly one segment, for the arms whose item is a single id.
    let one = || match item {
        Some(text) if !text.is_empty() && !text.contains('/') => Ok(text),
        _ => Err(NotALink),
    };
    match slug {
        "control" => none(View::Control),
        "kb" => none(View::Kb),
        "git" => none(View::Git),
        "db" => none(View::Db),
        "storage" => none(View::Storage),
        "api" => none(View::Api),
        "logs" => none(View::Logs),
        // Everything up to the fragment, however many segments that is.
        "ide" => {
            let key = decode(item.ok_or(NotALink)?)?;
            path_ok(&crate::state::editor::from_tab_key(&key).0)?;
            Ok(View::Ide { key })
        }
        "explorer" => {
            let path = decode(item.ok_or(NotALink)?)?;
            path_ok(&path)?;
            Ok(View::Explorer { path })
        }
        "queries" => {
            let path = decode(item.ok_or(NotALink)?)?;
            path_ok(&path)?;
            Ok(View::Query { path })
        }
        "terminal" => Ok(View::Terminal {
            pane: one()?.parse::<PaneId>().map_err(|_| NotALink)?,
        }),
        "tasks" => Ok(View::Tasks {
            task: one()?.parse::<TaskId>().map_err(|_| NotALink)?,
        }),
        "chat" => Ok(View::Chat {
            chat: one()?.parse::<ChatId>().map_err(|_| NotALink)?,
        }),
        // A page id, not a path — so one segment, and no `path_ok` to answer: what the id names
        // is a row in the catalogue, and a page that is not in it is drawn as unwritten.
        "help" => Ok(View::Help {
            page: decode(one()?)?,
        }),
        "agents" => Ok(View::Agents {
            agent: one()?.parse::<AgentId>().map_err(|_| NotALink)?,
        }),
        // A selection, then optionally which half of the inspector is up, then — where the link
        // names one — which subagent of that agent is being read. The delegate is last and unsplit, so a `Task` call id holding a `/` survives.
        "teams" => {
            let item = item.ok_or(NotALink)?;
            let mut parts = item.splitn(3, '/');
            let sel = parts.next().ok_or(NotALink)?;
            let tab = parts.next();
            let subagent = parts.next();
            // The `s:`/`a:` prefix is forced: both ids are 26-character ULIDs and the text alone
            // cannot tell a session from an agent.
            let selection = match sel.split_once(':') {
                Some(("s", id)) => {
                    if subagent.is_some() {
                        // A session has no delegate. Naming one is a different string, not a
                        // refinement of this one.
                        return Err(NotALink);
                    }
                    TeamsSelection::Session(id.parse::<SessionId>().map_err(|_| NotALink)?)
                }
                Some(("a", id)) => {
                    let agent = id.parse::<AgentId>().map_err(|_| NotALink)?;
                    match subagent {
                        None => TeamsSelection::Agent(agent),
                        Some(sub) => {
                            let subagent = decode(sub)?;
                            if subagent.is_empty() {
                                return Err(NotALink);
                            }
                            TeamsSelection::Subagent { agent, subagent }
                        }
                    }
                }
                _ => return Err(NotALink),
            };
            let tab = match tab {
                None | Some("chat") => TeamsInspectorTab::Chat,
                Some("tasks") => TeamsInspectorTab::Tasks,
                Some(_) => return Err(NotALink),
            };
            Ok(View::Teams { selection, tab })
        }
        _ => Err(NotALink),
    }
}

fn print_locus(locus: &Locus) -> String {
    match locus {
        Locus::Line { line } => format!("L{line}"),
        Locus::Span { from, to } => format!("L{from}-{to}"),
        Locus::Viewport { x, y, scale } => format!("v={x},{y},{scale}"),
        Locus::Node { key } => format!("n={}", encode(key)),
        // A slug that would read back as a line, a viewport, a node — or as another slug, which
        // is what a leading `a=` does — has to say it is a slug, or the round trip changes it.
        Locus::Anchor { slug } => match parse_locus(slug) {
            Ok(Some(Locus::Anchor { slug: read })) if &read == slug => encode(slug),
            _ => format!("a={}", encode(slug)),
        },
    }
}

/// A fragment, already unescaped. Tried in order, with the anchor as the catch-all.
fn parse_locus(frag: &str) -> Result<Option<Locus>, NotALink> {
    if frag.is_empty() {
        return Ok(None);
    }
    if let Some(rest) = frag.strip_prefix('L')
        && rest.starts_with(|c: char| c.is_ascii_digit())
    {
        let locus = match rest.split_once('-') {
            None => Locus::Line { line: line(rest)? },
            Some((from, to)) => {
                let (from, to) = (line(from)?, line(to)?);
                // Written backwards means the same two lines.
                Locus::Span {
                    from: from.min(to),
                    to: from.max(to),
                }
            }
        };
        return Ok(Some(locus));
    }
    if let Some(rest) = frag.strip_prefix("v=") {
        let mut numbers = rest.split(',');
        let mut next = || -> Result<f32, NotALink> {
            numbers
                .next()
                .ok_or(NotALink)?
                .parse::<f32>()
                .map_err(|_| NotALink)
        };
        let (x, y, scale) = (next()?, next()?, next()?);
        if numbers.next().is_some() {
            return Err(NotALink);
        }
        return Ok(Some(Locus::Viewport { x, y, scale }));
    }
    if let Some(key) = frag.strip_prefix("n=") {
        return Ok(Some(Locus::Node {
            key: key.to_string(),
        }));
    }
    let slug = frag.strip_prefix("a=").unwrap_or(frag);
    Ok(Some(Locus::Anchor {
        slug: slug.to_string(),
    }))
}

/// A one-based line number. Line zero is not a line.
fn line(text: &str) -> Result<u32, NotALink> {
    match text.parse::<u32>() {
        Ok(0) | Err(_) => Err(NotALink),
        Ok(line) => Ok(line),
    }
}

/// The interface's mirror of `kubiq-host`'s `files::path::components`: no `..`, nothing rooted or
/// prefixed, no NUL. The host stays the actual boundary — this only keeps a nonsense link from
/// being offered as a place to go.
fn path_ok(path: &str) -> Result<(), NotALink> {
    if path.contains('\0') {
        return Err(NotALink);
    }
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(NotALink);
            }
        }
    }
    Ok(())
}

/// Escape exactly what the grammar would otherwise read: the escape mark, the fragment mark, the
/// query mark, the space that ends a link in running prose, and the control bytes. **UTF-8 passes
/// through raw**, because a link to `_docs/café.md` is meant to be read by a person.
fn encode(text: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'%' | b'#' | b'?' | b' ' | 0x00..=0x1f | 0x7f => {
                out.extend_from_slice(format!("%{byte:02X}").as_bytes())
            }
            _ => out.push(byte),
        }
    }
    // Every byte kept is one of the input's own, so what comes out is the input's UTF-8.
    String::from_utf8(out).unwrap_or_default()
}

/// Undo [`encode`]. A malformed escape fails the whole parse rather than surviving as itself:
/// half a link is worse than none.
fn decode(text: &str) -> Result<String, NotALink> {
    let raw = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < raw.len() {
        if raw[at] == b'%' {
            let hex = raw.get(at + 1..at + 3).ok_or(NotALink)?;
            let hex = std::str::from_utf8(hex).map_err(|_| NotALink)?;
            out.push(u8::from_str_radix(hex, 16).map_err(|_| NotALink)?);
            at += 3;
        } else {
            out.push(raw[at]);
            at += 1;
        }
    }
    String::from_utf8(out).map_err(|_| NotALink)
}

/// Whether `target` opens with a URI scheme (`^[A-Za-z][A-Za-z0-9+.-]*:`).
fn has_scheme(target: &str) -> bool {
    let mut chars = target.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars
            .take_while(|c| *c != ':')
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        && target.contains(':')
}

/// Split the `:line` or `:line:col` a compiler or an agent writes after a path — `src/app.rs:42`,
/// `src/app.rs:42:7`. The column is dropped: a line is the one place the editor is sent to. A
/// path with no such suffix, or one that would be empty without it, comes back whole.
pub fn split_line_suffix(path: &str) -> (&str, Option<Locus>) {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let Some((head, last)) = path.rsplit_once(':').filter(|(_, last)| digits(last)) else {
        return (path, None);
    };
    let (head, at) = match head.rsplit_once(':') {
        Some((rest, line)) if digits(line) => (rest, line),
        _ => (head, last),
    };
    match line(at) {
        Ok(line) if !head.is_empty() => (head, Some(Locus::Line { line })),
        _ => (path, None),
    }
}

/// A link that names a file by its absolute path — `/abs/path`, or `file:///abs/path` — with
/// an optional `#L12` fragment or `:line[:col]` suffix. The path comes back unescaped, the place
/// in it as a locus; anything else is `None`, and which project (if any) holds the path is the
/// caller's question.
pub fn file_link(target: &str) -> Option<(String, Option<Locus>)> {
    let target = target.trim();
    let rest = match target.get(..5) {
        Some(head) if head.eq_ignore_ascii_case("file:") => {
            let rest = &target[5..];
            match rest.strip_prefix("//") {
                // `file://host/path`: only the local host is a file this window can open.
                Some(authority) => {
                    let cut = authority.find('/')?;
                    let host = &authority[..cut];
                    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                        return None;
                    }
                    &authority[cut..]
                }
                None => rest,
            }
        }
        _ => target,
    };
    if !rest.starts_with('/') {
        return None;
    }
    let (path, frag) = match rest.find('#') {
        Some(cut) => (&rest[..cut], Some(&rest[cut + 1..])),
        None => (rest, None),
    };
    let path = decode(path).ok()?;
    if path.contains('\0') {
        return None;
    }
    let (path, suffix) = split_line_suffix(&path);
    let locus = match frag {
        Some(frag) => parse_locus(&decode(frag).ok()?).ok()?,
        None => suffix,
    };
    Some((path.to_string(), locus))
}

/// A link written *inside a document*, resolved against that document.
///
/// **`..` pops here, where the host refuses it.** That is not an inconsistency: the host only ever
/// holds paths it handed out, so a `..` reaching it is a probe and gets refused; a document holds
/// paths a human wrote, where `../src/app.rs` is the ordinary way to name a sibling folder. A pop
/// with nothing left on the stack is the escapes-the-project-root rejection, and that is where the
/// two rules meet again.
pub fn resolve_relative(project: ProjectId, doc_path: &str, target: &str) -> Option<Destination> {
    let target = target.trim();
    if target.starts_with(SCHEME) {
        // The document's own project is what `kubiq://./…` means here — the reader is standing in
        // it, and it is the only project a document being read in this window could be about.
        return parse_link(target, Some(project)).ok();
    }
    // Any other URI scheme is somewhere else entirely, never a path in this project. The caller
    // hands the web and mail on and `file:` to `file_link`; `javascript:` and the rest are nothing.
    // `app.rs:42` reads as a scheme too, and is the one shape that is a path after all — but only
    // with a `.` or `/` in it: a bare `localhost:8080` is a host and port, not a file.
    if has_scheme(target) {
        return match split_line_suffix(target) {
            (path, Some(locus)) if !has_scheme(path) && path.contains(['.', '/']) => {
                let mut dest = resolve_relative(project, doc_path, path)?;
                dest.locus = Some(locus);
                Some(dest)
            }
            _ => None,
        };
    }
    if let Some(frag) = target.strip_prefix('#') {
        return Some(Destination {
            project,
            view: View::Ide {
                key: doc_path.to_string(),
            },
            lens: None,
            workspace: None,
            locus: parse_locus(&decode(frag).ok()?).ok()?,
        });
    }

    let (path, frag) = match target.find('#') {
        Some(cut) => (&target[..cut], Some(&target[cut + 1..])),
        None => (target, None),
    };
    let path = decode(path).ok()?;
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    // A `#` fragment says where; without one, a `:line[:col]` suffix may.
    let (path, suffix) = match frag {
        Some(_) => (path.as_str(), None),
        None => split_line_suffix(&path),
    };

    // From the document's folder, not the document.
    let mut stack: Vec<String> = Vec::new();
    for component in Path::new(doc_path).components() {
        match component {
            Component::Normal(name) => stack.push(name.to_string_lossy().to_string()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    stack.pop();

    for component in Path::new(path).components() {
        match component {
            Component::Normal(name) => stack.push(name.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                stack.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if stack.is_empty() {
        return None;
    }
    Some(Destination {
        project,
        view: View::Ide {
            key: stack.join("/"),
        },
        lens: None,
        workspace: None,
        locus: match frag {
            Some(frag) => parse_locus(&decode(frag).ok()?).ok()?,
            None => suffix,
        },
    })
}
