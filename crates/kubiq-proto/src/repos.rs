//! Cloning a repository: where a clone comes from, what a listing returns, and how far a clone
//! has got.
//!
//! A **clone** is how a project enters the catalogue from somewhere other than a folder the user
//! already has. It ends in exactly the same place an [`crate::messages::Message::AddProject`] does
//! — a registered project — which is why there is no clone-success message: the clone registers
//! the project and `ProjectAdded` is the signal.
//!
//! Nothing here holds material. A [`RepoSource::Connection`] names the connection whose token the
//! host lends the clone; the token itself never crosses, on the rule [`crate::connectors`] states.
//!
//! [`parse_repo_url`] is the one place repository-URL sniffing lives. Both the clone modal and the
//! omni search call it, so "is this text a repository?" has a single answer rather than two that
//! drift.

use serde::{Deserialize, Serialize};

use crate::ids::{CloneId, ConnectionId};

/// One repository as a provider listed it.
///
/// Flat and provider-neutral: the interface draws a row, and nothing here is a handle to fetch
/// more with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRepo {
    /// The provider's own identifier — `owner/name` on GitHub, a number on GitLab. Opaque to
    /// Kubiq: it is carried back to the host, never parsed here.
    pub id: String,
    /// The bare name, which is what a folder is called by default.
    pub name: String,
    /// The name a user would recognise, owner included.
    pub full_name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// What a clone checks out when no branch is asked for. `None` where the provider did not say.
    #[serde(default)]
    pub default_branch: Option<String>,
    pub private: bool,
    pub clone_url: String,
    /// When it last saw a push, as the provider wrote it. A string because the interface owns how
    /// a date reads and the host does not parse one it only passes on.
    #[serde(default)]
    pub pushed_at: Option<String>,
}

/// Where a clone comes from.
///
/// The two arms differ in one thing that matters: a connection lends its token, so a private
/// repository is reachable, and a bare https URL is anonymous. The interface picks by how the
/// user got here — a row in a listing, or a URL they pasted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepoSource {
    /// Through an authenticated identity. `repo` is the provider's own identifier, as
    /// [`RemoteRepo::id`] gave it.
    Connection {
        connection: ConnectionId,
        repo: String,
        clone_url: String,
    },
    /// A URL and nothing else. Over https it is anonymous: whatever the network allows
    /// unauthenticated is what it can reach. Over ssh it uses the host's ssh chain, the agent and
    /// `~/.ssh`.
    Url(String),
}

/// One clone, as it is asked for.
///
/// `parent` is the folder the clone is created *inside*; the destination is `parent/name`. Split
/// rather than sent as one path because the interface offers the folder and the name as two
/// fields, and joining them is the host's business — it is the half that touches disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneRequest {
    pub clone_id: CloneId,
    pub source: RepoSource,
    /// The branch to check out. `None` is the repository's default.
    #[serde(default)]
    pub branch: Option<String>,
    /// Fetch only the tip. Cheap and usually enough; wrong the moment anyone wants history.
    #[serde(default)]
    pub shallow: bool,
    pub parent: String,
    pub name: String,
    /// Whether this is a throwaway. An ephemeral project lands under the ephemeral root and is the
    /// only kind Kubiq will delete a folder for — which is why the flag travels with the request
    /// rather than being decided after the clone has already written somewhere.
    #[serde(default)]
    pub ephemeral: bool,
}

/// How far a clone has got. One `ClonePending` per change, terminated by a registered project or
/// by exactly one `CloneFailed`.
///
/// Typed rather than a percentage because the phases are not comparable: counting has no total to
/// divide by, and a checkout's numbers are files where receiving's are objects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneStage {
    /// Working out what to clone from where — the listing lookup, the redirect, the handshake.
    Resolving,
    /// The remote is counting objects. There is no total yet, which is the whole reason this is a
    /// stage of its own.
    Counting,
    /// Objects arriving. `bytes` is what has been read, which is the number that keeps moving when
    /// a single large object stalls the count.
    Receiving {
        received: u32,
        total: u32,
        bytes: u64,
    },
    /// Writing the working tree, in files.
    CheckingOut { done: u32, total: u32 },
    /// Cloned; taking the folder into the catalogue. The next thing the interface hears is
    /// `ProjectAdded`.
    Registering,
}

/// Why a clone, or a listing, did not happen.
///
/// Typed for the reason [`crate::connectors::ConnectError`] is: each of these needs a different
/// sentence, and most name something the user can fix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneError {
    /// The transfer failed: a reset, a timeout, no route.
    Network(String),
    /// The credential was refused, or there was none and the repository is not public. Over ssh,
    /// no key the agent holds or `~/.ssh` has was accepted.
    Auth,
    /// The ssh host key is not one this machine trusts: unknown, or changed. The detail is
    /// libgit2's own sentence.
    HostKey(String),
    /// No such repository, or none this identity can see — the provider does not distinguish, and
    /// neither does this.
    NotFound,
    /// The destination folder is already there. Refused rather than merged into: a clone that
    /// lands in someone's existing work is the failure nobody can undo.
    Exists,
    /// A URL Kubiq will not fetch from: anything but `https://` or an ssh URL
    /// ([`is_fetchable_url`]).
    Unsupported(String),
    /// The host declined for a reason of its own: a path outside the roots it will write to, a
    /// name that is not a folder name.
    Refused(String),
}

/// A repository URL, taken apart.
///
/// `clone_url` keeps the transport the text arrived in. An https URL is normalised to
/// `https://<host>/<owner>/<name>.git`. An ssh URL stays ssh, with its user, its port and its path
/// exactly as typed: `user@host:path` or `ssh://[user@]host[:port]/path`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedRepo {
    /// The host name only. No user and no port.
    pub host: String,
    /// The owner, or the full group path on a provider with subgroups: `group/sub`. Empty for an
    /// ssh path with no folder before the name, such as `git@host:repo.git`.
    pub owner: String,
    pub name: String,
    pub clone_url: String,
}

/// GitHub paths that look like `owner/name` and are not. Not a list of every reserved word — the
/// ones a user plausibly pastes, so a settings page does not offer itself as a repository.
const NOT_REPOS: [&str; 5] = [
    "settings",
    "marketplace",
    "orgs",
    "notifications",
    "explore",
];

/// Hosts whose `owner/name` path is a repository without a `.git` suffix to say so. Any other host
/// has to end in `.git`, which is the only way to tell a repository from a page.
const KNOWN_HOSTS: [&str; 2] = ["github.com", "gitlab.com"];

/// An ssh URL, taken apart. `path` is as typed, which is what a clone needs: `team/thing`,
/// `v3/org/proj/repo` and `/srv/git/repo.git` all stay as they are. `owner` and `name` are for
/// display only, with the `.git` and any leading `/` taken off.
struct SshUrl<'a> {
    user: Option<&'a str>,
    host: &'a str,
    port: Option<&'a str>,
    path: &'a str,
    owner: &'a str,
    name: &'a str,
    scp: bool,
}

/// A user, a host or a path part with a space or a control character in it is not a URL. Search
/// text such as `error in user@db:5432/app` has to fail here.
fn clean(part: &str) -> bool {
    !part.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Split `user@host:path` (scp-like, any user) or `ssh://[user@]host[:port]/path`.
///
/// The user is limited to letters, digits, `.`, `_` and `-`, and the host to letters, digits, `.`
/// and `-`. A password in the user part is refused: a secret does not belong in a URL that is
/// stored and logged. The path needs a last segment, and no empty segment before it. This is the
/// one function both [`is_fetchable_url`] and [`parse_repo_url`] ask.
fn ssh_parts(text: &str) -> Option<SshUrl<'_>> {
    if !clean(text) {
        return None;
    }
    let (user, host, port, path, scp) = if let Some(rest) = text.strip_prefix("ssh://") {
        let (authority, path) = rest.split_once('/')?;
        let (user, hostport) = match authority.rsplit_once('@') {
            Some((user, hostport)) => (Some(user), hostport),
            None => (None, authority),
        };
        let (host, port) = match hostport.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (hostport, None),
        };
        (user, host, port, path, false)
    } else if text.contains("://") {
        return None;
    } else {
        let (user, rest) = text.split_once('@')?;
        let (host, path) = rest.split_once(':')?;
        (Some(user), host, None, path, true)
    };
    let user_ok = user.is_none_or(|u| {
        !u.is_empty()
            && !u.starts_with('-')
            && u.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    });
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let host_ok = !host.is_empty()
        && !host.starts_with('-')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    if !(user_ok && port_ok && host_ok) {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let (owner, name) = match trimmed.trim_start_matches('/').rsplit_once('/') {
        Some((owner, name)) => (owner, name),
        None => ("", trimmed.trim_start_matches('/')),
    };
    if name.is_empty() || (!owner.is_empty() && owner.split('/').any(str::is_empty)) {
        return None;
    }
    Some(SshUrl {
        user,
        host,
        port,
        path,
        owner,
        name,
        scp,
    })
}

/// Is this a URL this build can fetch: `https://`, or an ssh URL in either form?
///
/// The one answer every check shares: the clone modal, the clone itself, the branch listing and a
/// knowledge-base git source. `http://`, `git://` and `file://` are not.
pub fn is_fetchable_url(url: &str) -> bool {
    let url = url.trim();
    match url.strip_prefix("https://") {
        Some(rest) => !rest.is_empty(),
        None => ssh_parts(url).is_some(),
    }
}

/// Is this an ssh URL, in either form?
pub fn is_ssh_url(url: &str) -> bool {
    ssh_parts(url.trim()).is_some()
}

/// Is this text a repository URL, and which one?
///
/// Total by construction: every rejection is `None`, and nothing here panics on input a user typed
/// into a search field one character at a time. Hand-rolled rather than a URL crate because the
/// question is narrower than parsing a URL — a query string or a fragment is a page, not a clone
/// target, so it is rejected rather than dropped.
pub fn parse_repo_url(text: &str) -> Option<ParsedRepo> {
    let text = text.trim();
    // A page's URL, not a repository's: refuse rather than silently clone what is left of it.
    if text.contains('?') || text.contains('#') {
        return None;
    }

    if let Some(ssh) = ssh_parts(text) {
        let host = ssh.host.to_ascii_lowercase();
        let user = ssh.user.map(|user| format!("{user}@")).unwrap_or_default();
        let clone_url = if ssh.scp {
            format!("{user}{host}:{}", ssh.path)
        } else {
            let port = ssh.port.map(|port| format!(":{port}")).unwrap_or_default();
            format!("ssh://{user}{host}{port}/{}", ssh.path)
        };
        return Some(ParsedRepo {
            clone_url,
            host,
            owner: ssh.owner.to_string(),
            name: ssh.name.to_string(),
        });
    }

    let rest = text.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;

    let host = host.trim_end_matches('/').to_ascii_lowercase();
    if host.is_empty() || host.contains('@') {
        return None;
    }

    let path = path.trim_end_matches('/');
    let had_git = path.ends_with(".git");
    let path = path.strip_suffix(".git").unwrap_or(path);
    // Without a `.git` suffix, only the hosts we know the path shape of are repositories.
    if !had_git && !KNOWN_HOSTS.contains(&host.as_str()) {
        return None;
    }

    let (owner, name) = path.rsplit_once('/')?;
    if owner.is_empty() || name.is_empty() || owner.split('/').any(str::is_empty) {
        return None;
    }
    // Subgroups are a GitLab thing; a deep path on GitHub is a page inside a repository.
    let first = owner.split('/').next().unwrap_or(owner);
    if host == "github.com" && (owner.contains('/') || NOT_REPOS.contains(&first)) {
        return None;
    }

    Some(ParsedRepo {
        clone_url: format!("https://{host}/{owner}/{name}.git"),
        host,
        owner: owner.to_string(),
        name: name.to_string(),
    })
}
