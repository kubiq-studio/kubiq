//! Who signed a package: the key of an author, and the signature over `SHA256SUMS`.
//!
//! A hash says that the code is the same. A signature says that the author is the same, and that is
//! what an update has to prove to keep its answers and its data. It does not say who the author is.
//! See `docs/safe-mode.md`.

use std::io::Write as _;
use std::path::Path;

use anyhow::{Context as _, anyhow, bail};
use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};

use crate::grants::{hex, sha256_hex};
pub use crate::permissions::short;

/// The entry of a package that holds the signature.
pub const FILE: &str = "SIGNATURE";
/// Another use of the same key, or another version of this format, starts with another text.
const DOMAIN: &str = "kubiq space package signature 1";
const HEAD: &str = "kubiq-space-signature 1";
const KEY_HEAD: &str = "kubiq-space-private-key 1";

/// The key that signed a package. Only a check of the signature gives one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer([u8; 32]);

impl Signer {
    /// The sha256 of the public key. This names the author, and nothing shorter does.
    pub fn fingerprint(&self) -> String {
        sha256_hex(&self.0)
    }
}

/// What is signed. Each part has its length in front, so no part can lend bytes to its neighbour.
/// `SHA256SUMS` covers every other file, so this covers the package.
fn message(id: &str, version: &str, sums: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sums.len() + 256);
    for part in [DOMAIN.as_bytes(), id.as_bytes(), version.as_bytes(), sums] {
        out.extend_from_slice(&(part.len() as u64).to_le_bytes());
        out.extend_from_slice(part);
    }
    out
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut out = [0; N];
    if text.len() != N * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn render(key: &[u8; 32], signature: &[u8; 64]) -> String {
    format!("{HEAD}\nkey {}\nsignature {}\n", hex(key), hex(signature))
}

/// Check the bytes of `SIGNATURE` for this id, this version and these `SHA256SUMS`.
pub fn verify(file: &[u8], id: &str, version: &str, sums: &[u8]) -> anyhow::Result<Signer> {
    let odd = || anyhow!("{FILE} is not a signature as `pack` writes it.");
    let text = std::str::from_utf8(file).map_err(|_| odd())?;
    let mut lines = text.lines().skip(1);
    let mut field = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ');
    let key: [u8; 32] = field("key").and_then(unhex).ok_or_else(odd)?;
    let signature: [u8; 64] = field("signature").and_then(unhex).ok_or_else(odd)?;
    // One signature has one text: no second signature, no other case of a letter, no other line end.
    if render(&key, &signature) != text {
        return Err(odd());
    }
    // The strict check also refuses a key of small order, for which one signature fits many texts.
    VerifyingKey::from_bytes(&key)
        .and_then(|k| {
            k.verify_strict(
                &message(id, version, sums),
                &Signature::from_bytes(&signature),
            )
        })
        .map_err(|_| {
            anyhow!("{FILE} does not fit this package. The key did not sign these files for {id} {version}.")
        })?;
    Ok(Signer(key))
}

/// The private key of an author.
pub struct SecretKey(SigningKey);

impl SecretKey {
    /// Make a key and write it to a new file that only its owner can read.
    pub fn create(path: &Path) -> anyhow::Result<SecretKey> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed)
            .map_err(|e| anyhow!("no random numbers from the system: {e}"))?;
        let mut options = std::fs::OpenOptions::new();
        // A key that is written over is lost, and with it every update of its spaces.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                anyhow!(
                    "{} exists. A key file is never written over.",
                    path.display()
                )
            }
            _ => anyhow!("cannot write {}: {e}", path.display()),
        })?;
        file.write_all(format!("{KEY_HEAD}\n{}\n", hex(&seed)).as_bytes())
            .and_then(|_| file.sync_all())
            .with_context(|| format!("cannot write {}", path.display()))?;
        Ok(SecretKey(SigningKey::from_bytes(&seed)))
    }

    pub fn load(path: &Path) -> anyhow::Result<SecretKey> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(path)
                .with_context(|| format!("cannot read {}", path.display()))?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                bail!(
                    "Other users can read {}. Run `chmod 600` on it.",
                    path.display()
                );
            }
        }
        let bytes =
            std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let seed = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|t| t.trim_end().strip_prefix(KEY_HEAD))
            .and_then(|t| unhex(t.trim()))
            .ok_or_else(|| {
                anyhow!(
                    "{} is not a key file of `spaces-cli keygen`.",
                    path.display()
                )
            })?;
        Ok(SecretKey(SigningKey::from_bytes(&seed)))
    }

    pub fn signer(&self) -> Signer {
        Signer(self.0.verifying_key().to_bytes())
    }

    /// The text of `SIGNATURE`.
    pub fn sign(&self, id: &str, version: &str, sums: &[u8]) -> String {
        let signature = self.0.sign(&message(id, version, sums));
        render(&self.0.verifying_key().to_bytes(), &signature.to_bytes())
    }

    /// Is this key in a text, with or without the rest of its file?
    pub fn is_in(&self, data: &[u8]) -> bool {
        String::from_utf8_lossy(data).contains(&hex(self.0.as_bytes()))
    }
}

/// Is there a key file of anybody in these bytes? The words alone are not a key, so a text that
/// explains the format is none.
pub fn holds_a_key(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    text.match_indices(KEY_HEAD).any(|(at, _)| {
        let rest = text[at + KEY_HEAD.len()..].trim_start().as_bytes();
        rest.len() >= 64 && rest[..64].iter().all(u8::is_ascii_hexdigit)
    })
}
