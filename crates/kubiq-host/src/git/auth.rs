//! The one credential chain every network git call uses: fetch, pull, push, a project clone, a
//! knowledge-base source and the branch listing behind both forms.
//!
//! libssh2 through git2. For an ssh remote the chain offers the ssh agent first, then
//! `~/.ssh/id_ed25519`, `id_rsa` and `id_ecdsa`. For an https remote it offers the user's git
//! credential helper. A caller that already holds a token for an https remote sets its own
//! callback instead and does not use this chain.

use std::path::PathBuf;

use git2::RemoteCallbacks;

/// `url` with any userinfo taken out of its authority, so a token written into a remote URL never
/// reaches the log. Every URL this module logs goes through here.
pub fn redact_url(url: &str) -> String {
    let start = url.find("://").map_or(0, |at| at + 3);
    let end = url[start..].find('/').map_or(url.len(), |at| start + at);
    match url[start..end].rfind('@') {
        Some(at) => format!("{}{}", &url[..start], &url[start + at + 1..]),
        None => url.to_string(),
    }
}

pub(crate) fn remote_auth() -> RemoteCallbacks<'static> {
    let mut auth = Auth::default();
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(move |url, username, allowed| auth.cred(url, username, allowed));
    callbacks
}

/// Every credential source is offered once. libgit2 calls the callback again after each rejected
/// credential and stops only when the callback fails, so a source offered twice — a credential
/// helper holding a stale token — loops for ever and the fetch never answers.
#[derive(Default)]
pub(crate) struct Auth {
    calls: usize,
    tried_username: bool,
    tried_agent: bool,
    tried_key: usize,
    tried_helper: bool,
    tried_default: bool,
}

const SSH_KEYS: &[&str] = &["id_ed25519", "id_rsa", "id_ecdsa"];

/// A ceiling on callback calls, above the number of sources, in case a source is added without
/// its own `tried_` flag.
const MAX_AUTH_CALLS: usize = 8;

impl Auth {
    fn cred(
        &mut self,
        url: &str,
        username: Option<&str>,
        allowed: git2::CredentialType,
    ) -> Result<git2::Cred, git2::Error> {
        self.calls += 1;
        if self.calls > MAX_AUTH_CALLS {
            tracing::warn!(
                "git auth for {}: gave up after {MAX_AUTH_CALLS} attempts",
                redact_url(url)
            );
            return Err(gave_up());
        }
        let user = username.unwrap_or("git");

        // libgit2 asks for a username before any key when the URL did not carry one.
        if allowed.contains(git2::CredentialType::USERNAME) && !self.tried_username {
            self.tried_username = true;
            return git2::Cred::username(user);
        }

        if allowed.contains(git2::CredentialType::SSH_KEY) {
            if !self.tried_agent {
                self.tried_agent = true;
                if let Ok(cred) = git2::Cred::ssh_key_from_agent(user) {
                    return Ok(cred);
                }
            }
            if let Some(home) = home_dir() {
                let ssh = home.join(".ssh");
                while self.tried_key < SSH_KEYS.len() {
                    let name = SSH_KEYS[self.tried_key];
                    self.tried_key += 1;
                    let private = ssh.join(name);
                    if !private.is_file() || key_needs_passphrase(&private) {
                        continue;
                    }
                    if let Ok(cred) = git2::Cred::ssh_key(user, None, &private, None) {
                        return Ok(cred);
                    }
                }
            }
        }

        if allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) && !self.tried_helper {
            self.tried_helper = true;
            if let Ok(config) = git2::Config::open_default()
                && let Ok(cred) = git2::Cred::credential_helper(&config, url, username)
            {
                tracing::debug!("git auth for {}: credential helper", redact_url(url));
                return Ok(cred);
            }
        }

        if allowed.contains(git2::CredentialType::DEFAULT) && !self.tried_default {
            self.tried_default = true;
            return git2::Cred::default();
        }

        tracing::warn!("git auth for {}: no credential left to try", redact_url(url));
        Err(gave_up())
    }
}

/// The error the chain ends with. Its code is [`git2::ErrorCode::Auth`], which is how a caller
/// tells a refused credential from a network failure.
fn gave_up() -> git2::Error {
    git2::Error::new(
        git2::ErrorCode::Auth,
        git2::ErrorClass::Ssh,
        "authentication failed",
    )
}

/// Whether the key file at `path` is encrypted. libssh2 cannot ask for a passphrase, and a key
/// that needs one makes the whole transport fail outside `GIT_EAUTH`, so a later usable key would
/// never be tried. An unreadable file counts as unusable.
fn key_needs_passphrase(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|text| is_encrypted_key(&text))
}

/// Does this private key text need a passphrase? A PEM key says `ENCRYPTED` in its header. An
/// OpenSSH key names its cipher right after the magic, and `none` means it is not encrypted.
pub(crate) fn is_encrypted_key(text: &str) -> bool {
    const OPENSSH: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
    let text = text.trim_start();
    let Some(rest) = text.strip_prefix(OPENSSH) else {
        return text
            .lines()
            .take(3)
            .any(|line| line.contains("ENCRYPTED"));
    };
    let body: Vec<u8> = rest
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .take(64)
        .collect();
    let bytes = decode_base64_prefix(&body);
    const MAGIC: &[u8] = b"openssh-key-v1\0";
    let Some(after) = bytes.strip_prefix(MAGIC) else {
        // Not a format this check knows. Offer the key and let libssh2 judge it.
        return false;
    };
    let Some((len, after)) = after.split_first_chunk::<4>() else {
        return false;
    };
    let len = u32::from_be_bytes(*len) as usize;
    match after.get(..len) {
        Some(cipher) => cipher != b"none",
        None => false,
    }
}

/// The bytes a base64 prefix stands for. Stops at the first `=` or character outside the
/// alphabet. A last partial group yields the bytes it completes.
fn decode_base64_prefix(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in text {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}


/// What a failed ssh or https fetch means, as one plain sentence for a log or a row.
///
/// Auth and host-key failures name what to fix. Anything else keeps libgit2's own words, with any
/// userinfo already out of them by libgit2.
pub fn describe(error: &git2::Error, url: &str) -> String {
    match failure(error) {
        Failure::Auth => auth_sentence(url),
        Failure::HostKey => host_key_sentence(error),
        Failure::Other => error.message().to_string(),
    }
}

/// The three ways a transport error is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Auth,
    HostKey,
    Other,
}

/// Sorts a libgit2 error. The credential callback gives up with [`ErrorCode::Auth`]; a host key
/// libssh2 does not accept is [`git2::ErrorCode::Certificate`] of class `Ssh`. A TLS certificate
/// failure has the same code and class `Ssl`, and stays an ordinary failure with libgit2's words.
pub fn failure(error: &git2::Error) -> Failure {
    match error.code() {
        git2::ErrorCode::Auth => Failure::Auth,
        git2::ErrorCode::Certificate if error.class() == git2::ErrorClass::Ssh => Failure::HostKey,
        _ => Failure::Other,
    }
}

/// The sentence for a refused credential. Over ssh it says which keys were tried.
pub fn auth_sentence(url: &str) -> String {
    if kubiq_proto::repos::is_ssh_url(url) {
        "ssh refused every key: the ssh agent and ~/.ssh/id_ed25519, id_rsa and id_ecdsa. A key with a passphrase must be loaded in the agent. Add a key to the agent or to ~/.ssh and give it access to the repository.".to_string()
    } else {
        "That credential was refused, or the repository is not public.".to_string()
    }
}

/// The sentence for a host key the machine does not trust. libgit2 does not trust a host that is
/// missing from `~/.ssh/known_hosts`, so the fix is to connect once with `ssh` and accept it.
pub fn host_key_sentence(error: &git2::Error) -> String {
    format!(
        "The ssh host key is not trusted ({}). Connect once with the ssh command to add the host to ~/.ssh/known_hosts.",
        error.message()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libgit2_links_ssh() {
        assert!(
            git2::Version::get().ssh(),
            "git@host:path remotes need libgit2's ssh transport"
        );
    }

    #[test]
    fn a_failure_is_sorted_by_its_code() {
        let make = |code| git2::Error::new(code, git2::ErrorClass::Ssh, "x");
        assert_eq!(failure(&make(git2::ErrorCode::Auth)), Failure::Auth);
        assert_eq!(
            failure(&make(git2::ErrorCode::Certificate)),
            Failure::HostKey
        );
        // A TLS certificate is not an ssh host key.
        let tls = git2::Error::new(
            git2::ErrorCode::Certificate,
            git2::ErrorClass::Ssl,
            "certificate invalid",
        );
        assert_eq!(failure(&tls), Failure::Other);
        assert_eq!(describe(&tls, "https://h/a/b.git"), "certificate invalid");
        assert_eq!(failure(&make(git2::ErrorCode::NotFound)), Failure::Other);
    }

    #[test]
    fn the_auth_sentence_names_the_keys_over_ssh_only() {
        assert!(auth_sentence("git@host:a/b.git").contains("~/.ssh"));
        assert!(auth_sentence("ssh://host/a/b.git").contains("agent"));
        assert!(!auth_sentence("https://host/a/b.git").contains("ssh"));
    }

    #[test]
    fn a_host_key_failure_points_at_known_hosts() {
        let error = git2::Error::new(git2::ErrorCode::Certificate, git2::ErrorClass::Ssh, "bad");
        assert!(describe(&error, "git@h:a/b.git").contains("known_hosts"));
    }

    #[test]
    fn an_encrypted_key_is_recognised() {
        // The first bytes of an OpenSSH key body: the magic, then the cipher name.
        let openssh = |body: &str| {
            format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{body}\n-----END OPENSSH PRIVATE KEY-----\n")
        };
        assert!(!is_encrypted_key(&openssh(
            "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAA="
        )));
        assert!(is_encrypted_key(&openssh(
            "b3BlbnNzaC1rZXktdjEAAAAACmFlczI1Ni1jdHIAAAAEbm9uZQAAAAA="
        )));
        // PEM: a legacy header line, and a PKCS#8 title.
        assert!(is_encrypted_key(
            "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,AB\n\nxx\n"
        ));
        assert!(is_encrypted_key(
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\nxx\n-----END ENCRYPTED PRIVATE KEY-----\n"
        ));
        assert!(!is_encrypted_key("-----BEGIN RSA PRIVATE KEY-----\nMIIE\n"));
        assert!(!is_encrypted_key("not a key"));
    }

    #[test]
    fn exhausted_sources_fail_with_an_auth_code() {
        let mut auth = Auth::default();
        let mut last = None;
        for _ in 0..12 {
            match auth.cred("ssh://h/a.git", Some("git"), git2::CredentialType::USERNAME) {
                Ok(_) => {}
                Err(error) => {
                    last = Some(error);
                    break;
                }
            }
        }
        assert_eq!(last.expect("it gives up").code(), git2::ErrorCode::Auth);
    }

    #[test]
    fn redact_url_drops_userinfo_only() {
        use super::redact_url;
        assert_eq!(
            redact_url("https://user:tok3n@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            redact_url("https://x-access-token:t@ghe.example:8443/a@b.git"),
            "https://ghe.example:8443/a@b.git"
        );
        assert_eq!(
            redact_url("ssh://git@host:22/repo.git"),
            "ssh://host:22/repo.git"
        );
        assert_eq!(redact_url("git@github.com:a/b.git"), "github.com:a/b.git");
        assert_eq!(
            redact_url("https://github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(redact_url("/srv/repos/a.git"), "/srv/repos/a.git");
    }
}
