//! Passwords, and the random secrets behind sessions and API tokens.
//!
//! A password is stored only as an Argon2id hash. A session or token secret is
//! 32 random bytes the caller holds as base64url; the database holds only its
//! SHA-256, so a copy of the database signs nobody in.

use argon2::password_hash::{PasswordHash, SaltString};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

/// Counted in characters, not bytes, so a passphrase in any script is held to
/// the same length.
pub const MIN_PASSWORD_LEN: usize = 12;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("a password needs at least {MIN_PASSWORD_LEN} characters")]
    TooShort,
    #[error("the password could not be hashed: {0}")]
    Hash(String),
}

/// Argon2id with the crate's defaults, and a fresh 16-byte salt.
pub fn hash_password(plain: &str) -> Result<String, SecretError> {
    if plain.chars().count() < MIN_PASSWORD_LEN {
        return Err(SecretError::TooShort);
    }
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).expect("the system random source");
    let salt = SaltString::encode_b64(&salt).map_err(|e| SecretError::Hash(e.to_string()))?;
    Argon2::default()
        .hash_password(plain.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| SecretError::Hash(e.to_string()))
}

/// False for a wrong password and for a stored value that is not a hash at
/// all: neither signs anyone in, and neither is worth a panic.
pub fn verify_password(plain: &str, stored: &str) -> bool {
    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default()
            .verify_password(plain.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

/// 32 random bytes as base64url without padding: 43 characters, safe in a
/// cookie and a header without escaping.
pub fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system random source");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// What the database stores in place of a secret.
pub fn digest(secret: &str) -> Vec<u8> {
    Sha256::digest(secret.as_bytes()).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_verifies_against_its_own_hash_only() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("correct horse batterY", &h));
        assert!(!verify_password(
            "correct horse battery",
            "not-a-phc-string"
        ));
    }

    #[test]
    fn two_hashes_of_one_password_differ() {
        let a = hash_password("correct horse battery").unwrap();
        let b = hash_password("correct horse battery").unwrap();
        assert_ne!(a, b, "the salt did not change");
        assert!(verify_password("correct horse battery", &a));
        assert!(verify_password("correct horse battery", &b));
    }

    #[test]
    fn short_passwords_are_refused() {
        assert!(matches!(
            hash_password("12345678901"),
            Err(SecretError::TooShort)
        ));
        assert!(hash_password("123456789012").is_ok());
    }

    #[test]
    fn the_stored_form_is_argon2id() {
        assert!(hash_password("correct horse battery")
            .unwrap()
            .starts_with("$argon2id$"));
    }

    #[test]
    fn secrets_are_43_url_safe_chars_and_do_not_repeat() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            let s = new_secret();
            assert_eq!(s.len(), 43, "{s}");
            assert!(
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "{s}"
            );
            assert!(seen.insert(s), "a secret repeated");
        }
    }

    #[test]
    fn digest_is_sha256() {
        let hex: String = digest("abc").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
