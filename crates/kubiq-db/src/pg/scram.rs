//! The SCRAM-SHA-256 verifier of a role password, computed on the client.
//!
//! `CREATE ROLE … PASSWORD` and `ALTER ROLE … PASSWORD` accept a verifier in place of the clear
//! password, and the server stores it as it is. psql's `\password` and libpq's
//! `PQencryptPasswordConn` do the same, so the clear password never reaches the server, its
//! statement log or `pg_stat_activity`. The format is the server's own
//! (`src/common/scram-common.c`): `SCRAM-SHA-256$<iterations>:<salt>$<StoredKey>:<ServerKey>`, each
//! binary part in standard base64.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// The server's default `scram_iterations`.
pub const ITERATIONS: u32 = 4096;
/// The salt length libpq uses.
const SALT_LEN: usize = 16;

/// The verifier of `password`, with a fresh random salt.
pub fn verifier(password: &str) -> String {
    let salt: [u8; SALT_LEN] = rand::random();
    verifier_with(password, &salt, ITERATIONS)
}

/// The verifier of `password` with a given salt and iteration count.
pub fn verifier_with(password: &str, salt: &[u8], iterations: u32) -> String {
    let (stored, server) = keys(password, salt, iterations);
    format!(
        "SCRAM-SHA-256${iterations}:{}${}:{}",
        STANDARD.encode(salt),
        STANDARD.encode(stored),
        STANDARD.encode(server)
    )
}

/// `(StoredKey, ServerKey)` (RFC 5802 §3).
fn keys(password: &str, salt: &[u8], iterations: u32) -> ([u8; 32], [u8; 32]) {
    // libpq: a password SASLprep refuses is used as its raw bytes
    let prepared =
        stringprep::saslprep(password).map_or_else(|_| password.to_string(), |p| p.into_owned());
    let salted = hi(prepared.as_bytes(), salt, iterations);
    let client_key = hmac(&salted, b"Client Key");
    let stored: [u8; 32] = Sha256::digest(client_key).into();
    (stored, hmac(&salted, b"Server Key"))
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// `Hi(str, salt, i)`: PBKDF2 with HMAC-SHA-256, one block.
fn hi(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut first = salt.to_vec();
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac(password, &first);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac(password, &u);
        out.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7677 §3: user `user`, password `pencil`. The verifier alone must check the client's
    /// proof and produce the server's signature of that exchange.
    #[test]
    fn the_rfc_7677_exchange_checks_against_the_verifier() {
        let salt = STANDARD.decode("W22ZaJ0SNY7soEsUEjb6gQ==").unwrap();
        let v = verifier_with("pencil", &salt, 4096);
        let (head, keys) = v
            .split_once('$')
            .and_then(|(_, rest)| rest.split_once('$'))
            .unwrap();
        assert_eq!(head, "4096:W22ZaJ0SNY7soEsUEjb6gQ==");
        assert!(v.starts_with("SCRAM-SHA-256$4096:"));
        let (stored, server) = keys.split_once(':').unwrap();
        let stored = STANDARD.decode(stored).unwrap();
        let server = STANDARD.decode(server).unwrap();

        let auth = "n=user,r=rOprNGfwEbeRWgbNEkqO,\
                    r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096,\
                    c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
        assert_eq!(
            STANDARD.encode(hmac(&server, auth.as_bytes())),
            "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="
        );
        let proof = STANDARD
            .decode("dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=")
            .unwrap();
        let signature = hmac(&stored, auth.as_bytes());
        let client_key: Vec<u8> = proof
            .iter()
            .zip(signature.iter())
            .map(|(a, b)| a ^ b)
            .collect();
        assert_eq!(Sha256::digest(&client_key).as_slice(), stored.as_slice());
    }

    #[test]
    fn a_fresh_verifier_has_the_server_shape_and_a_new_salt() {
        let a = verifier("s3cret");
        let b = verifier("s3cret");
        assert_ne!(a, b);
        assert!(!a.contains("s3cret"));
        let parts: Vec<&str> = a.split(['$', ':']).collect();
        assert_eq!(parts[0], "SCRAM-SHA-256");
        assert_eq!(parts[1], "4096");
        assert_eq!(STANDARD.decode(parts[2]).unwrap().len(), SALT_LEN);
        assert_eq!(STANDARD.decode(parts[3]).unwrap().len(), 32);
        assert_eq!(STANDARD.decode(parts[4]).unwrap().len(), 32);
    }
}
